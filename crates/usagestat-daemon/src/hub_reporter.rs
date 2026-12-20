//! Reports this machine's own usage to the hub it has joined with `usagestat hub
//! join`. Sends what the daemon already knows; a report never starts a
//! provider check or a log scan.
use crate::{AppState, hub, local_usage_cache};
use chrono::Utc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use usagestat_core::hub::{Access, Connection, ConnectionStatus, Link};
use usagestat_core::storage::Watched;

const EVERY: Duration = Duration::from_secs(5 * 60);
const FIRST_RETRY: Duration = Duration::from_secs(10);

/// Why a report was not accepted.
#[derive(Debug)]
struct Refusal {
    message: String,
    /// Likely to pass by itself soon.
    temporary: bool,
}

pub fn start(state: Arc<Mutex<AppState>>, shutdown: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let mut status = ConnectionStatus::load()
            .unwrap_or_default()
            .unwrap_or_default();
        let mut due = Instant::now();
        let mut retry = FIRST_RETRY;
        let mut current: Option<(Connection, Link)> = None;
        let mut file = Watched::default();
        while !shutdown.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_secs(1));
            let saved: Option<Connection> =
                match Connection::file().and_then(|path| file.get(&path)) {
                    Ok(saved) => saved,
                    Err(error) => {
                        log::debug!("hub connection could not be read: {error}");
                        continue;
                    }
                };
            // One that may only view has nothing to send.
            let saved = saved.filter(|saved| saved.access.contains(&Access::Report));
            let Some(saved) = saved else {
                current = None;
                continue;
            };
            if current.as_ref().is_none_or(|(known, _)| *known != saved) {
                // A new connection, or a request to leave: do not wait.
                due = Instant::now();
                retry = FIRST_RETRY;
                if status.connection != saved.id() {
                    status.connection = saved.id();
                    status.last_success = None;
                    status.last_error = None;
                    status.address = None;
                }
                current = match Link::new(&saved.pin) {
                    Ok(link) => Some((saved, link)),
                    Err(error) => {
                        fail(&mut status, &error);
                        None
                    }
                };
                if current.is_none() {
                    std::thread::sleep(Duration::from_secs(10));
                    continue;
                }
            }
            let Some((connection, link)) = &current else {
                continue;
            };
            if Instant::now() < due || !(connection.leaving || ready(&state)) {
                continue;
            }
            match send(&state, link, connection, &mut status) {
                Ok(()) => {
                    due = Instant::now() + EVERY;
                    retry = FIRST_RETRY;
                    status.last_success = Some(Utc::now());
                    status.last_error = None;
                    save(&status);
                    if connection.leaving {
                        log::info!("signed off from the hub");
                        if let Err(error) = connection.delete() {
                            log::warn!("hub connection could not be deleted: {error}");
                        }
                        current = None;
                    }
                }
                Err(refusal) => {
                    due = Instant::now() + if refusal.temporary { retry } else { EVERY };
                    retry = (retry * 2).min(EVERY);
                    fail(&mut status, &refusal.message);
                }
            }
        }
    });
}

/// Log a failure when it starts or changes, not every time it repeats.
fn fail(status: &mut ConnectionStatus, message: &str) {
    if status.last_error.as_deref() != Some(message) {
        log::warn!("usage was not reported to the hub: {message}");
        status.last_error = Some(message.to_string());
    }
    save(status);
}

fn save(status: &ConnectionStatus) {
    if let Err(error) = status.save() {
        log::warn!("hub connection status could not be saved: {error}");
    }
}

/// The first report waits for every provider and log source to be read once, so
/// a restart does not replace good numbers with a partial view.
fn ready(state: &Mutex<AppState>) -> bool {
    let guard = state.lock().expect("app state poisoned");
    guard.polled
        && hub::log_sources(&guard)
            .into_iter()
            .all(local_usage_cache::scanned)
}

fn send(
    state: &Mutex<AppState>,
    link: &Link,
    connection: &Connection,
    status: &mut ConnectionStatus,
) -> Result<(), Refusal> {
    let mut report = hub::own_usage(&state.lock().expect("app state poisoned"));
    report.is_final = connection.leaving;
    report.sequence = u64::try_from(Utc::now().timestamp_millis())
        .unwrap_or_default()
        .max(status.sequence + 1);
    // Saved first: a crash after sending must not reuse the number.
    status.sequence = report.sequence;
    save(status);
    let reply = link
        .send(
            &connection.addresses,
            status.address.as_deref(),
            "/v1/hub/report",
            |client, url| client.put(url).bearer_auth(&connection.token).json(&report),
        )
        .map_err(|error| Refusal {
            message: error.message,
            temporary: true,
        })?;
    status.address = Some(reply.address.clone());
    if reply.status == 204 {
        return Ok(());
    }
    Err(refusal(reply.status, reply.error()))
}

fn refusal(status: u16, code: &str) -> Refusal {
    let temporary = matches!(status, 502..=504);
    let message = match (status, code) {
        (401, "invalid_token") => {
            "the hub no longer knows this computer; run `usagestat hub pair` there and `usagestat hub join` here".into()
        }
        (403, "access_denied") => {
            "the hub lets this computer only view; pair it again without `--view-only` to send usage".into()
        }
        (404, "hub_disabled") => {
            "the hub is off: no computer is paired with it".into()
        }
        (400, "invalid_report") => {
            "the hub did not understand the report; update usagestat on the older of the two machines".into()
        }
        (409, "old_report") => {
            "the hub has a newer report from this computer; check this computer's clock".into()
        }
        _ if temporary => format!("the hub is temporarily unavailable (HTTP {status})"),
        _ => format!("the hub did not accept the report (HTTP {status}); update usagestat on the older of the two machines"),
    };
    Refusal { message, temporary }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_restarting_hub_is_retried_early() {
        for (status, code, temporary, says) in [
            (401, "invalid_token", false, "hub join"),
            (403, "access_denied", false, "--view-only"),
            (404, "hub_disabled", false, "off"),
            (404, "not_found", false, "HTTP 404"),
            (502, "", true, "temporarily"),
            (503, "storage_unavailable", true, "temporarily"),
        ] {
            let refusal = refusal(status, code);
            assert_eq!(refusal.temporary, temporary, "{status} {code}");
            assert!(refusal.message.contains(says), "{}", refusal.message);
        }
    }
}
