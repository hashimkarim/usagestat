//! Antigravity quota through the official `agy usage --json` command.
//!
//! Google's Antigravity terms forbid using Antigravity credentials in
//! third-party software, and third-party tools must not call its internal
//! language-server interfaces or poll unattended. usagestat therefore only runs
//! the unmodified CLI with fixed arguments under the user's own environment and
//! never reads its credentials. Scheduled probes run it at most once per
//! [`THROTTLE`] for each provider instance and otherwise return the last
//! reading; a manual refresh bypasses the throttle. A process-wide lock keeps
//! one `agy` process at a time, so concurrent probes reuse the fresh reading.

use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use usagestat_core::{ProbeTrigger, paths, process};

pub const THROTTLE: Duration = Duration::from_secs(5 * 60);
const TIMEOUT: Duration = Duration::from_secs(30);
const OUTPUT_LIMIT_BYTES: usize = 1024 * 1024;
const ARGS: [&str; 2] = ["usage", "--json"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// `agy` exited and its output is attached, whatever it reports.
    Exited,
    NotInstalled,
    TimedOut,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub outcome: Outcome,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// When `agy` produced this reading.
    pub fetched_at: DateTime<Utc>,
    /// True when the throttle served an earlier reading instead of running `agy`.
    pub cached: bool,
}

impl Reading {
    fn without_output(outcome: Outcome) -> Self {
        Self {
            outcome,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            fetched_at: Utc::now(),
            cached: false,
        }
    }

    /// A reading the plugin can display: a clean exit reporting `SUCCESS`.
    fn succeeded(&self) -> bool {
        self.outcome == Outcome::Exited
            && self.exit_code == Some(0)
            && serde_json::from_str::<serde_json::Value>(&self.stdout)
                .is_ok_and(|value| value.get("status").and_then(|s| s.as_str()) == Some("SUCCESS"))
    }
}

struct Entry {
    attempted: Instant,
    /// What every probe in this throttle window returns.
    served: Reading,
    last_success: Option<Reading>,
}

static STATE: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);

/// Read Antigravity usage for one provider instance.
pub fn usage(key: &str, trigger: ProbeTrigger) -> Reading {
    throttled(key, trigger, Instant::now(), run)
}

fn throttled(
    key: &str,
    trigger: ProbeTrigger,
    now: Instant,
    run: impl FnOnce() -> Reading,
) -> Reading {
    // Held across the run: one `agy` at a time, and a waiting probe sees the
    // reading the running one records.
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let entries = guard.get_or_insert_with(HashMap::new);
    if trigger == ProbeTrigger::Scheduled
        && let Some(entry) = entries.get(key)
        && now.saturating_duration_since(entry.attempted) < THROTTLE
    {
        return cached(&entry.served);
    }
    let reading = run();
    // Nothing ran, so there is nothing to throttle.
    if reading.outcome == Outcome::NotInstalled {
        return reading;
    }
    let previous = entries.remove(key).and_then(|entry| entry.last_success);
    // A slow or failed run keeps showing the last reading. agy reporting an
    // account or version problem replaces it, so the user sees what to fix.
    let (served, last_success) = match (reading.succeeded(), reading.outcome, previous) {
        (true, ..) => (reading.clone(), Some(reading)),
        (false, Outcome::TimedOut | Outcome::Failed, Some(success)) => {
            (cached(&success), Some(success))
        }
        (false, ..) => (reading, None),
    };
    entries.insert(
        key.to_string(),
        Entry {
            attempted: now,
            served: served.clone(),
            last_success,
        },
    );
    served
}

fn cached(reading: &Reading) -> Reading {
    Reading {
        cached: true,
        ..reading.clone()
    }
}

fn run() -> Reading {
    #[cfg(test)]
    if let Some(reading) = tests::fake_run() {
        return reading;
    }
    let Some(mut command) = command() else {
        return Reading::without_output(Outcome::NotInstalled);
    };
    command
        .args(ARGS)
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match process::run(command, TIMEOUT, OUTPUT_LIMIT_BYTES) {
        Ok(output) => Reading {
            outcome: Outcome::Exited,
            exit_code: output.status.code(),
            stdout: process::decode_output(&output.stdout),
            stderr: process::decode_output(&output.stderr),
            fetched_at: Utc::now(),
            cached: false,
        },
        Err(error) => {
            log::warn!("[plugin:antigravity] agy usage failed: {error}");
            Reading::without_output(if error.kind() == std::io::ErrorKind::TimedOut {
                Outcome::TimedOut
            } else {
                Outcome::Failed
            })
        }
    }
}

/// `agy` on PATH, then the installer's usual locations, which a service
/// manager's minimal PATH often omits.
fn command() -> Option<Command> {
    if let Ok(command) = process::command("agy") {
        return Some(command);
    }
    if std::env::var_os("USAGESTAT_HELPER_PATH").is_some_and(|value| !value.is_empty()) {
        return None;
    }
    let mut candidates = Vec::new();
    if let Some(home) = paths::home_dir() {
        candidates.push(home.join(".local").join("bin").join("agy"));
    }
    #[cfg(not(windows))]
    candidates.extend(["/opt/homebrew/bin/agy", "/usr/local/bin/agy"].map(Into::into));
    candidates
        .into_iter()
        .find_map(|path: std::path::PathBuf| process::command(path).ok())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static FAKE: RefCell<Option<(Reading, usize)>> = const { RefCell::new(None) };
    }

    /// Replace `agy` on this thread with a fixed reading; see [`fake_runs`].
    pub(crate) fn fake_agy(stdout: &str, stderr: &str, exit_code: i32) {
        FAKE.with(|fake| {
            *fake.borrow_mut() = Some((
                Reading {
                    outcome: Outcome::Exited,
                    exit_code: Some(exit_code),
                    stdout: stdout.into(),
                    stderr: stderr.into(),
                    fetched_at: Utc::now(),
                    cached: false,
                },
                0,
            ))
        });
    }

    pub(crate) fn fake_runs() -> usize {
        FAKE.with(|fake| fake.borrow().as_ref().map_or(0, |(_, runs)| *runs))
    }

    pub(super) fn fake_run() -> Option<Reading> {
        FAKE.with(|fake| {
            fake.borrow_mut().as_mut().map(|(reading, runs)| {
                *runs += 1;
                reading.clone()
            })
        })
    }

    const SUCCESS: &str = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[]}}}"#;

    fn exited(stdout: &str, exit_code: i32) -> Reading {
        Reading {
            exit_code: Some(exit_code),
            stdout: stdout.into(),
            ..Reading::without_output(Outcome::Exited)
        }
    }

    fn key(name: &str) -> String {
        format!("agy-test-{name}-{:?}", std::thread::current().id())
    }

    #[test]
    fn scheduled_probes_within_five_minutes_reuse_the_last_reading() {
        let key = key("throttle");
        let start = Instant::now();
        let mut runs = 0;
        let mut probe = |trigger, at: Duration| {
            throttled(&key, trigger, start + at, || {
                runs += 1;
                exited(SUCCESS, 0)
            })
        };
        let first = probe(ProbeTrigger::Scheduled, Duration::ZERO);
        assert!(!first.cached);
        let second = probe(ProbeTrigger::Scheduled, Duration::from_secs(299));
        assert!(second.cached);
        assert_eq!(second.fetched_at, first.fetched_at);
        assert!(!probe(ProbeTrigger::Scheduled, Duration::from_secs(300)).cached);
        assert_eq!(runs, 2);
    }

    #[test]
    fn manual_refresh_bypasses_the_throttle() {
        let key = key("manual");
        let start = Instant::now();
        let mut runs = 0;
        for (trigger, at) in [
            (ProbeTrigger::Scheduled, 0),
            (ProbeTrigger::Manual, 10),
            (ProbeTrigger::Scheduled, 20),
        ] {
            throttled(&key, trigger, start + Duration::from_secs(at), || {
                runs += 1;
                exited(SUCCESS, 0)
            });
        }
        assert_eq!(runs, 2, "the manual run restarts the window");
    }

    #[test]
    fn a_slow_run_keeps_the_last_success_for_its_whole_window() {
        let key = key("timeout");
        let start = Instant::now();
        let first = throttled(&key, ProbeTrigger::Scheduled, start, || exited(SUCCESS, 0));
        let later = start + THROTTLE;
        for (trigger, at) in [
            (ProbeTrigger::Scheduled, later),
            (ProbeTrigger::Scheduled, later + Duration::from_secs(60)),
        ] {
            let served = throttled(&key, trigger, at, || {
                Reading::without_output(Outcome::TimedOut)
            });
            assert!(served.cached && served.succeeded(), "{served:?}");
            assert_eq!(served.fetched_at, first.fetched_at);
        }
    }

    #[test]
    fn an_account_problem_replaces_the_last_success_for_its_whole_window() {
        let key = key("signed-out");
        let start = Instant::now();
        let signed_out = || exited("", 1);
        throttled(&key, ProbeTrigger::Scheduled, start, || exited(SUCCESS, 0));
        assert_eq!(
            throttled(&key, ProbeTrigger::Manual, start, signed_out).exit_code,
            Some(1)
        );
        let served = throttled(&key, ProbeTrigger::Scheduled, start, || {
            panic!("throttled probe must not run agy")
        });
        assert!(served.cached && served.exit_code == Some(1), "{served:?}");
        // The success is gone: a later timeout shows the timeout.
        let timed_out = throttled(&key, ProbeTrigger::Manual, start, || {
            Reading::without_output(Outcome::TimedOut)
        });
        assert_eq!(timed_out.outcome, Outcome::TimedOut);
    }

    #[test]
    fn a_missing_cli_is_not_throttled() {
        let key = key("missing");
        let start = Instant::now();
        let mut runs = 0;
        for _ in 0..2 {
            throttled(&key, ProbeTrigger::Scheduled, start, || {
                runs += 1;
                Reading::without_output(Outcome::NotInstalled)
            });
        }
        assert_eq!(runs, 2);
    }

    #[test]
    fn concurrent_probes_share_one_agy_run() {
        let key = key("concurrent");
        let runs = std::sync::atomic::AtomicUsize::new(0);
        let start = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    throttled(&key, ProbeTrigger::Scheduled, start, || {
                        runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(50));
                        exited(SUCCESS, 0)
                    })
                });
            }
        });
        assert_eq!(runs.into_inner(), 1);
    }
}
