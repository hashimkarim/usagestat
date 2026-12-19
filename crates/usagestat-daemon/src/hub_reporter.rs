//! Reports this machine's own usage to a remote hub, if `usagestat hub connect`
//! named one. Sends what the daemon already knows; a report never starts a
//! provider check or a log scan.
use crate::{AppState, hub, local_usage_cache};
use anyhow::{Context, Result};
use chrono::Utc;
use reqwest::{StatusCode, blocking::Client, redirect::Policy};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use usagestat_core::hub::{Connection, ConnectionStatus, base_url};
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
        let mut current: Option<(Connection, Client)> = None;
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
                }
                current = match client(&saved) {
                    Ok(client) => Some((saved, client)),
                    Err(error) => {
                        fail(&mut status, &error.to_string());
                        None
                    }
                };
                if current.is_none() {
                    std::thread::sleep(Duration::from_secs(10));
                    continue;
                }
            }
            let Some((connection, client)) = &current else {
                continue;
            };
            if Instant::now() < due || !(connection.leaving || ready(&state)) {
                continue;
            }
            match send(&state, client, connection, &mut status) {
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

fn client(connection: &Connection) -> Result<Client> {
    // The file can be edited by hand; never send the token somewhere unsafe.
    let url = base_url(&connection.url).map_err(anyhow::Error::msg)?;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut client = Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(30))
        .user_agent(concat!("usagestat/", env!("CARGO_PKG_VERSION")));
    if url.starts_with("http://") {
        client = client.no_proxy();
    }
    client.build().context("create the hub client")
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
    client: &Client,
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
    let reply = client
        .put(connection.report_url())
        .bearer_auth(&connection.token)
        .json(&report)
        .send()
        .map_err(|error| Refusal {
            message: if error.is_timeout() {
                "the hub did not answer in time".into()
            } else {
                // Without the URL: reqwest's own text repeats it.
                format!("the hub cannot be reached: {}", cause(&error.without_url()))
            },
            temporary: true,
        })?;
    let code = reply.status();
    if code == StatusCode::NO_CONTENT {
        return Ok(());
    }
    let body: serde_json::Value = reply.json().unwrap_or_default();
    Err(refusal(
        code.as_u16(),
        body["error"].as_str().unwrap_or_default(),
    ))
}

/// The innermost reason, such as "connection refused" or a certificate error.
fn cause(error: &dyn std::error::Error) -> String {
    let mut error = error;
    while let Some(source) = error.source() {
        error = source;
    }
    error.to_string()
}

fn refusal(status: u16, code: &str) -> Refusal {
    let temporary = matches!(status, 502..=504);
    let message = match (status, code) {
        (401, "invalid_token") => {
            "the hub does not accept this token; create one with `usagestat hub token add` on the hub".into()
        }
        (403, "wrong_role") => {
            "this token can only read; create one on the hub with `--role report`".into()
        }
        (404, "hub_disabled") => {
            "the hub is off: it has no tokens, or its daemon does not listen on a loopback address".into()
        }
        (400, "invalid_report") => {
            "the hub did not understand the report; update usagestat on the older of the two machines".into()
        }
        (409, "old_report") => {
            "the hub has a newer report under this name; check this machine's clock and that no other machine uses its token".into()
        }
        _ if temporary => format!("the hub is temporarily unavailable (HTTP {status})"),
        _ => format!("no usagestat hub at this address (HTTP {status})"),
    };
    Refusal { message, temporary }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_restarting_hub_is_retried_early() {
        for (status, code, temporary, says) in [
            (401, "invalid_token", false, "token"),
            (403, "wrong_role", false, "--role report"),
            (404, "hub_disabled", false, "off"),
            (404, "", false, "no usagestat hub"),
            (302, "", false, "no usagestat hub"),
            (200, "", false, "no usagestat hub"),
            (502, "", true, "temporarily"),
            (503, "storage_unavailable", true, "temporarily"),
        ] {
            let refusal = refusal(status, code);
            assert_eq!(refusal.temporary, temporary, "{status} {code}");
            assert!(refusal.message.contains(says), "{}", refusal.message);
        }
    }
}
