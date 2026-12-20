//! Remote hub: usage readings that can leave the machine they were taken on.
//! `specs/remote-hub/contract.md` owns the formats and rules. The daemon serves
//! the hub; the daemon and the CLI share `Link` to reach one.
mod address;
mod clients;
mod combine;
mod connection;
mod identity;
mod link;
mod pairing;
mod report;

pub use address::{Address, HubConfig, Trust};
pub use clients::{Access, Clients, Peer};
pub use combine::{Hub, snapshot};
pub use connection::{Connection, ConnectionStatus, PortStatus, base_url};
pub use identity::{Identity, machine_id, random_hex};
pub use link::{Link, Reply, Unreachable};
pub use pairing::{HubInfo, PairAnswer, PairError, PairRequest, PairingCode, PeerInfo, PeerKind};
pub use report::{CostRow, Machine, MergeError, REPORT_SCHEMA, Reading, Report, Source};

use crate::model::ProviderState;
use crate::{MetricLine, UsageSnapshot};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// Providers whose logs the daemon reads itself, so their costs can be added up.
pub const COST_PROVIDERS: &[&str] = &["claude", "codex", "gemini", "amp"];

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// An opaque key for the account a limit belongs to, or `None` when any part is
/// missing: half an identity could merge two people's limits.
pub fn account_key(provider_id: &str, parts: &[impl AsRef<str>]) -> Option<String> {
    if parts.is_empty() || parts.iter().any(|part| part.as_ref().trim().is_empty()) {
        return None;
    }
    let mut text = format!("usagestat-account-v1\0{provider_id}");
    for part in parts {
        text.push('\0');
        text.push_str(part.as_ref());
    }
    Some(sha256_hex(text.as_bytes()))
}

pub fn is_account_key(key: &str) -> bool {
    key.len() == 64 && is_lower_hex(key)
}

fn is_lower_hex(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Names a configured provider on its machine without revealing what it is called.
pub fn instance_id(provider_key: &str) -> String {
    sha256_hex(provider_key.as_bytes())[..8].to_string()
}

pub fn is_machine_name(name: &str) -> bool {
    let valid = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    (1..=64).contains(&name.len())
        && name.bytes().next().is_some_and(valid)
        && name
            .bytes()
            .all(|byte| valid(byte) || byte == b'_' || byte == b'-')
}

/// A permanent machine ID. Also makes it safe as a file name.
pub fn is_machine_id(id: &str) -> bool {
    id.len() == 32 && is_lower_hex(id)
}

/// A host name as a machine name.
pub fn machine_name(host: &str) -> String {
    let name: String = host
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'a'..='z' | '0'..='9' | '-' | '_' => c,
            _ => '-',
        })
        .collect();
    let name: String = name
        .trim_start_matches(['-', '_'])
        .chars()
        .take(64)
        .collect();
    if name.is_empty() {
        "computer".into()
    } else {
        name
    }
}

/// What this computer calls itself: `machine` under `[sync]`, else its host name.
pub fn computer_name(sync: Option<&crate::sync::SyncConfig>) -> String {
    let name = sync.cloned().unwrap_or_default().machine_name();
    // Its fallback. macOS has neither a HOSTNAME for services nor /etc/hostname.
    #[cfg(unix)]
    let name = if name == "this-machine" {
        let mut buffer = [0_u8; 256];
        let found = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len() - 1) } == 0;
        let length = buffer.iter().position(|byte| *byte == 0).unwrap_or(0);
        match std::str::from_utf8(&buffer[..length]) {
            Ok(host) if found && !host.is_empty() => host.to_string(),
            _ => name,
        }
    } else {
        name
    };
    machine_name(&name)
}

/// `name`, or `name-2`, `name-3` and so on if it is taken.
pub fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_string();
    }
    (2..)
        .map(|count: usize| {
            let suffix = format!("-{count}");
            format!("{}{suffix}", &name[..name.len().min(64 - suffix.len())])
        })
        .find(|name| !taken(name))
        .expect("there is always a free number")
}

/// What the collector knows about a line that the line itself does not say.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LineNote {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub estimated: bool,
}

/// Private notes beside a cached reading. Never part of `UsageSnapshot`, which
/// the daemon's open routes return to any website.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadingRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_key: Option<String>,
    /// Hash of the login used, to tell "identity unavailable" from "switched".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
    /// By position, one for each metric line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<LineNote>,
}

impl ReadingRecord {
    /// Keep the known account when this reading could not name one but used the
    /// same login, or failed before it found a login at all.
    pub fn inherit_account(&mut self, previous: &Self, state: Option<ProviderState>) {
        let same_login = match &self.credential {
            Some(credential) => previous.credential.as_ref() == Some(credential),
            None => !matches!(
                state,
                Some(ProviderState::Ready | ProviderState::MissingAuth)
            ),
        };
        if self.account_key.is_none() && same_login {
            self.account_key = previous.account_key.clone();
            self.credential = previous.credential.clone();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HubMetric {
    #[serde(flatten)]
    pub line: MetricLine,
    /// Progress lines only. Unique in the reading and stable over time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// From local logs, so it describes one machine. Only in reports.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub estimated: bool,
}

/// A `UsageSnapshot` as the hub sends it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubSnapshot {
    pub provider_id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    pub metrics: Vec<HubMetric>,
    pub fetched_at: DateTime<Utc>,
    #[serde(default)]
    pub status_page_url: Option<String>,
    /// Always null: pace was computed when the reading was taken.
    #[serde(default)]
    pub pace: Option<()>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<ProviderState>,
    /// Labels of limit windows that ended since the reading.
    #[serde(default)]
    pub reset_windows: Vec<String>,
}

impl HubSnapshot {
    pub fn new(snapshot: &UsageSnapshot, record: &ReadingRecord, provider_id: &str) -> Self {
        let mut ids = BTreeSet::new();
        let metrics = snapshot
            .metrics
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let note = record.lines.get(index).cloned().unwrap_or_default();
                let id = match line {
                    MetricLine::Progress { label, .. } => {
                        let name = note.id.unwrap_or_else(|| label.clone());
                        let mut id = name.clone();
                        let mut count = 1;
                        while !ids.insert(id.clone()) {
                            count += 1;
                            id = format!("{name}#{count}");
                        }
                        Some(id)
                    }
                    _ => None,
                };
                HubMetric {
                    line: line.clone(),
                    id,
                    estimated: note.estimated,
                }
            })
            .collect();
        Self {
            provider_id: provider_id.to_string(),
            display_name: snapshot.display_name.clone(),
            source: snapshot.source.clone(),
            plan: snapshot.plan.clone(),
            metrics,
            fetched_at: snapshot.fetched_at,
            status_page_url: None,
            pace: None,
            state: snapshot.state,
            reset_windows: Vec::new(),
        }
    }

    /// At least one limit that has not reset since. A "no data" badge is not one.
    fn usable(&self, now: DateTime<Utc>) -> bool {
        self.metrics.iter().any(|metric| {
            matches!(metric.line, MetricLine::Progress { .. }) && !expired(&metric.line, now)
        })
    }

    fn failed(&self) -> bool {
        self.source.as_deref() == Some("error")
            || !matches!(
                self.state,
                None | Some(ProviderState::Ready | ProviderState::NoData)
            )
    }

    /// Ready to serve: without windows that ended, and without one machine's log
    /// totals when the provider's combined costs are shown instead.
    fn served(mut self, now: DateTime<Utc>, has_costs: bool) -> Self {
        self.state
            .get_or_insert(if self.source.as_deref() == Some("error") {
                ProviderState::Failed
            } else {
                ProviderState::Ready
            });
        self.metrics.retain_mut(|metric| {
            if expired(&metric.line, now) {
                if let MetricLine::Progress { label, .. } = &metric.line {
                    self.reset_windows.push(label.clone());
                }
                return false;
            }
            let shown = !(metric.estimated && has_costs);
            metric.estimated = false;
            shown
        });
        self
    }
}

fn expired(line: &MetricLine, now: DateTime<Utc>) -> bool {
    matches!(line, MetricLine::Progress { resets_at: Some(at), .. } if *at <= now)
}

/// Links open in a browser on the laptop, so only HTTPS ones leave the hub.
pub fn https_url(url: Option<&str>) -> Option<String> {
    url.filter(|url| url.starts_with("https://") && url.len() <= 2048)
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProgressFormat;

    #[test]
    fn account_keys_need_every_part_and_separate_people_and_workspaces() {
        let key = account_key("codex", &["workspace", "user-a"]).unwrap();
        assert!(is_account_key(&key));
        assert_eq!(account_key("codex", &["workspace", "user-a"]).unwrap(), key);
        assert_ne!(account_key("codex", &["workspace", "user-b"]).unwrap(), key);
        assert_ne!(
            account_key("claude", &["workspace", "user-a"]).unwrap(),
            key
        );
        // Parts are separated, so moving a character between them changes the key.
        assert_ne!(account_key("codex", &["workspaceu", "ser-a"]).unwrap(), key);
        assert_eq!(account_key("codex", &["workspace", " "]), None);
        assert_eq!(account_key("codex", &[] as &[&str]), None);
        assert!(!key.contains("user"));
    }

    #[test]
    fn a_reading_without_identity_keeps_the_account_only_for_the_same_login() {
        let known = ReadingRecord {
            account_key: Some("a".repeat(64)),
            credential: Some("login-1".into()),
            lines: vec![],
        };
        let kept = |credential: Option<&str>, state| {
            let mut record = ReadingRecord {
                credential: credential.map(str::to_owned),
                ..Default::default()
            };
            record.inherit_account(&known, Some(state));
            record.account_key.is_some()
        };
        assert!(kept(Some("login-1"), ProviderState::Failed));
        assert!(kept(Some("login-1"), ProviderState::Ready));
        assert!(!kept(Some("login-2"), ProviderState::Ready));
        assert!(kept(None, ProviderState::TimedOut));
        assert!(!kept(None, ProviderState::MissingAuth));
        assert!(!kept(None, ProviderState::Ready));
    }

    #[test]
    fn machine_names_come_from_host_names_and_stay_different() {
        for (host, name) in [
            ("My Mac.local", "my-mac-local"),
            ("--x", "x"),
            ("é", "computer"),
            (&"a".repeat(70), &"a".repeat(64)),
        ] {
            assert_eq!(machine_name(host), name);
            assert!(is_machine_name(name));
        }
        let long = "a".repeat(64);
        let second = unique_name(&long, |name| name == long);
        assert!(is_machine_name(&second) && second.ends_with("a-2"));
        assert_eq!(unique_name("x", |name| name != "x-3"), "x-3");
    }

    #[test]
    fn machine_names_are_plain() {
        for name in ["agent-1", "a", "0_x", "hub", &"a".repeat(64)] {
            assert!(is_machine_name(name), "{name}");
        }
        for name in ["", "Agent", "-a", "a/b", "..", "é", &"a".repeat(65)] {
            assert!(!is_machine_name(name), "{name}");
        }
    }

    fn progress(label: &str, resets_at: Option<&str>) -> MetricLine {
        MetricLine::Progress {
            label: label.into(),
            used: 1.0,
            limit: 100.0,
            format: ProgressFormat::Percent,
            resets_at: resets_at.map(|at| at.parse().unwrap()),
            period_duration_ms: None,
            detail: None,
            color: None,
        }
    }

    fn text(label: &str) -> MetricLine {
        MetricLine::Text {
            label: label.into(),
            value: "$1".into(),
            color: None,
            subtitle: None,
        }
    }

    #[test]
    fn serving_drops_ended_windows_and_only_the_estimated_lines() {
        let mut snapshot = UsageSnapshot::error("work", "Claude", "x");
        snapshot.metrics = vec![
            progress("Session", Some("2026-12-19T10:00:00Z")),
            progress("Weekly", Some("2026-12-25T10:00:00Z")),
            progress("Weekly", None),
            text("Today"),
            text("Today"),
        ];
        let mut record = ReadingRecord::default();
        record.lines.resize(4, LineNote::default());
        record.lines.push(LineNote {
            estimated: true,
            id: None,
        });
        let now = "2026-12-19T10:00:01Z".parse().unwrap();
        let hub = HubSnapshot::new(&snapshot, &record, "claude");
        let ids = |hub: &HubSnapshot| {
            hub.metrics
                .iter()
                .filter_map(|m| m.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&hub), ["Session", "Weekly", "Weekly#2"]);
        let served = hub.clone().served(now, true);
        assert_eq!(ids(&served), ["Weekly", "Weekly#2"]);
        assert_eq!(served.reset_windows, ["Session"]);
        assert_eq!(served.metrics.len(), 3, "billing's own Today line stays");
        assert_eq!(served.provider_id, "claude");
        let mut old = hub.clone();
        old.state = None;
        assert_eq!(
            old.clone().served(now, false).state,
            Some(ProviderState::Failed)
        );
        old.source = None;
        assert_eq!(old.served(now, false).state, Some(ProviderState::Ready));
        assert_eq!(hub.served(now, false).metrics.len(), 4);
        let json = serde_json::to_value(&served).unwrap();
        assert_eq!(json["pace"], serde_json::Value::Null);
        assert!(json["metrics"][2].get("estimated").is_none());
        assert_eq!(json["metrics"][0]["type"], "progress");
    }
}
