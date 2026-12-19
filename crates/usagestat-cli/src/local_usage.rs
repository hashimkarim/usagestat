//! Local token totals without reading session logs.
//!
//! Only the daemon keeps an incremental summary of the Claude and Codex logs.
//! A one-shot command asks for it, because ccusage rereads the whole history
//! on every run, whatever date range it is given.
use anyhow::Result;
use std::path::Path;
use std::time::{Duration, SystemTime};
use usagestat_core::{paths, usage_daily};
use usagestat_plugins::ccusage::{self, CcusageQueryOpts};

use crate::daemon;

/// Least time between ccusage scans made for `cost` reports.
const SCAN_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Plugin host entry point, see `register_local_usage_daily`. Without a
/// daemon the plugin shows its quotas and leaves local totals out.
pub fn plugin_daily(provider: &str, opts_json: &str) -> String {
    let answer =
        daemon::dashboard_base_url(None).and_then(|base| from_daemon(&base, provider, opts_json));
    answer.unwrap_or_else(|error| {
        log::debug!("local totals for {provider} unavailable: {error}");
        r#"{"status":"unavailable"}"#.into()
    })
}

fn from_daemon(base: &str, provider: &str, opts_json: &str) -> Result<String> {
    let url = reqwest::Url::parse_with_params(
        &format!("{base}/v1/local-usage/{provider}/recent"),
        [("opts", opts_json)],
    )?;
    Ok(daemon::local_client(Duration::from_secs(5))?
        .get(url)
        .send()?
        .error_for_status()?
        .text()?)
}

/// Scans with ccusage for a provider the daemon has never summarized and saves
/// the result, at most once per [`SCAN_INTERVAL`]. `None` when a recent scan
/// already ran or this one failed; saved rows then answer.
pub fn scan_if_due(provider: &str) -> Option<serde_json::Value> {
    let stamp = paths::data_dir()
        .ok()?
        .join(format!("ccusage-{provider}.stamp"));
    if !due(&stamp, SystemTime::now()) {
        return None;
    }
    // Stamp first, so a scan that times out is not repeated by every caller.
    if let Err(error) = usagestat_core::storage::write_atomic(&stamp, b"") {
        log::warn!("could not record the ccusage scan: {error}");
    }
    // A date range would not read less, so keep every day it reports.
    let opts = CcusageQueryOpts {
        provider: Some(provider.to_string()),
        ..Default::default()
    };
    let scanned = ccusage::query_daily(&opts, provider);
    let saved = match &scanned {
        Ok(data) => usage_daily::ingest_json(provider, &data.to_string()).unwrap_or_else(|error| {
            log::warn!("could not save ccusage totals: {error}");
            0
        }),
        Err(_) => 0,
    };
    // Nothing read (no runner, no logs) costs nothing to try again. Only a
    // failed run may have read the whole history for no result.
    if saved == 0 && scanned.as_ref().err().is_none_or(|e| e == "no_runner") {
        let _ = std::fs::remove_file(&stamp);
    }
    scanned.ok()
}

fn due(stamp: &Path, now: SystemTime) -> bool {
    std::fs::metadata(stamp)
        .and_then(|meta| meta.modified())
        .ok()
        // A stamp from the future (clock change) does not block scans.
        .and_then(|at| now.duration_since(at).ok())
        .is_none_or(|age| age >= SCAN_INTERVAL)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Answers one request and returns its request line.
    fn daemon_once(
        status: &'static str,
        body: &'static str,
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let read = stream.read(&mut request).unwrap();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            String::from_utf8_lossy(&request[..read])
                .lines()
                .next()
                .unwrap()
                .to_string()
        });
        (base, worker)
    }

    #[test]
    fn the_daemon_answers_for_the_plugins_options() {
        let (base, worker) = daemon_once("200 OK", r#"{"status":"warming"}"#);
        let opts = r#"{"since":"20261119","homePath":"/a b&c"}"#;
        assert_eq!(
            from_daemon(&base, "codex", opts).unwrap(),
            r#"{"status":"warming"}"#
        );
        let line = worker.join().unwrap();
        let target = line.split(' ').nth(1).unwrap();
        let url = reqwest::Url::parse(&format!("http://local{target}")).unwrap();
        assert_eq!(url.path(), "/v1/local-usage/codex/recent");
        assert_eq!(url.query_pairs().next().unwrap().1, opts);
    }

    #[test]
    fn an_older_or_stopped_daemon_is_an_error_not_an_answer() {
        let (base, worker) = daemon_once("400 Bad Request", r#"{"error":"x"}"#);
        assert!(from_daemon(&base, "codex", "{}").is_err());
        worker.join().unwrap();
        assert!(
            from_daemon(&base, "codex", "{}").is_err(),
            "nothing listens any more"
        );
    }

    #[test]
    fn a_scan_is_due_once_per_interval() {
        let dir = tempfile::tempdir().unwrap();
        let stamp = dir.path().join("stamp");
        let now = SystemTime::now();
        assert!(due(&stamp, now), "never scanned");
        std::fs::write(&stamp, "").unwrap();
        let written = std::fs::metadata(&stamp).unwrap().modified().unwrap();
        assert!(!due(&stamp, written));
        assert!(!due(
            &stamp,
            written + SCAN_INTERVAL - Duration::from_secs(1)
        ));
        assert!(due(&stamp, written + SCAN_INTERVAL));
        assert!(
            due(&stamp, written - Duration::from_secs(1)),
            "clock moved back"
        );
    }
}
