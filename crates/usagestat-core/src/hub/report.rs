//! A machine's report, and the record the hub keeps of it.
use super::{COST_PROVIDERS, HubSnapshot, is_account_key, is_lower_hex};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const REPORT_SCHEMA: &str = "usagestat.hub-report.v1";
const MAX_READINGS: usize = 256;
const MAX_DAYS: usize = 62;
/// A reading this far in the future has a wrong clock, not fresher data.
const CLOCK_TOLERANCE: Duration = Duration::minutes(5);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub schema: String,
    pub sequence: u64,
    pub version: String,
    /// The machine signs off: keep its costs, drop its readings and its token.
    #[serde(default, rename = "final", skip_serializing_if = "std::ops::Not::not")]
    pub is_final: bool,
    pub readings: Vec<Reading>,
    pub sources: Vec<Source>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub instance: String,
    pub provider_id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_key: Option<String>,
    #[serde(default)]
    pub status_page_url: Option<String>,
    #[serde(default)]
    pub usage_dashboard_url: Option<String>,
    pub snapshot: HubSnapshot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub provider_id: String,
    /// The latest log scan finished and read everything.
    pub complete: bool,
    pub daily: Vec<CostRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostRow {
    pub date: NaiveDate,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub reasoning_output_tokens: u64,
    pub total_tokens: u64,
    pub total_cost: f64,
    pub tokens_known: bool,
    pub cost_known: bool,
}

impl CostRow {
    pub fn empty(date: NaiveDate) -> Self {
        Self {
            date,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            reasoning_output_tokens: 0,
            total_tokens: 0,
            total_cost: 0.0,
            tokens_known: true,
            cost_known: true,
        }
    }

    pub fn add(&mut self, other: &Self) {
        for (total, value) in [
            (&mut self.input_tokens, other.input_tokens),
            (&mut self.output_tokens, other.output_tokens),
            (&mut self.cache_read_tokens, other.cache_read_tokens),
            (&mut self.cache_creation_tokens, other.cache_creation_tokens),
            (
                &mut self.reasoning_output_tokens,
                other.reasoning_output_tokens,
            ),
            (&mut self.total_tokens, other.total_tokens),
        ] {
            *total = total.saturating_add(value);
        }
        self.total_cost += other.total_cost;
        self.tokens_known &= other.tokens_known;
        self.cost_known &= other.cost_known;
    }
}

impl Report {
    /// Parse an uploaded report. Says what is wrong without quoting the report.
    pub fn parse(body: &[u8]) -> Result<Self, &'static str> {
        let report: Self = serde_json::from_slice(body).map_err(|_| "not a usagestat report")?;
        report.validate()?;
        Ok(report)
    }

    fn validate(&self) -> Result<(), &'static str> {
        if self.schema != REPORT_SCHEMA {
            return Err("unknown report schema; update the older of the two usagestat versions");
        }
        if self.version.len() > 64 || self.readings.len() > MAX_READINGS {
            return Err("report is too large");
        }
        let mut instances = BTreeSet::new();
        for reading in &self.readings {
            let id = reading.provider_id.as_str();
            if reading.instance.len() != 8
                || !is_lower_hex(&reading.instance)
                || !instances.insert(reading.instance.as_str())
                || id.is_empty()
                || id.len() > 64
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
                || reading.snapshot.provider_id != reading.provider_id
                || reading
                    .account_key
                    .as_deref()
                    .is_some_and(|key| !is_account_key(key))
            {
                return Err("invalid reading");
            }
        }
        let mut providers = BTreeSet::new();
        for source in &self.sources {
            let dates: BTreeSet<_> = source.daily.iter().map(|row| row.date).collect();
            if !providers.insert(source.provider_id.as_str())
                || dates.len() != source.daily.len()
                || source.daily.len() > MAX_DAYS
                || source
                    .daily
                    .iter()
                    .any(|row| !row.total_cost.is_finite() || row.total_cost < 0.0)
            {
                return Err("invalid usage source");
            }
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum MergeError {
    /// The hub already has a newer report from this machine.
    Old,
    /// This token sent its machine's last report.
    SignedOff,
}

/// An instance's newest reading and, separately, its newest one with limits, so
/// one failed check does not hide numbers that are still good.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Kept {
    pub newest: Reading,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usable: Option<Reading>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub id: String,
    sequence: u64,
    pub last_report_at: DateTime<Utc>,
    #[serde(default, rename = "final")]
    pub is_final: bool,
    /// `Peer::token_id` of the token that signed this machine off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    final_token: Option<String>,
    pub(super) readings: Vec<Kept>,
    pub(super) sources: Vec<Source>,
}

impl Machine {
    pub fn new(id: &str, now: DateTime<Utc>) -> Self {
        Self {
            id: id.to_string(),
            sequence: 0,
            last_report_at: now,
            is_final: false,
            final_token: None,
            readings: Vec::new(),
            sources: Vec::new(),
        }
    }

    /// The current Unix time in milliseconds, or one more than the last report's
    /// if the clock has not moved past it.
    pub fn next_sequence(&self, now: DateTime<Utc>) -> u64 {
        u64::try_from(now.timestamp_millis())
            .unwrap_or_default()
            .max(self.sequence + 1)
    }

    /// Whether this token sent its machine's last report.
    pub fn signed_off(&self, token_id: &str) -> bool {
        self.final_token.as_deref() == Some(token_id)
    }

    /// Accept a report sent with this token.
    pub fn receive(
        &mut self,
        report: Report,
        token_id: &str,
        now: DateTime<Utc>,
    ) -> Result<(), MergeError> {
        let repeat = report.is_final && report.sequence == self.sequence;
        if self.signed_off(token_id) && !repeat {
            return Err(MergeError::SignedOff);
        }
        self.merge(report, now)?;
        self.final_token = self.is_final.then(|| token_id.to_string());
        Ok(())
    }

    /// Replace what is held for this machine. A repeat of the current report
    /// changes nothing but the time it was last heard from.
    pub fn merge(&mut self, report: Report, now: DateTime<Utc>) -> Result<(), MergeError> {
        if report.sequence < self.sequence {
            return Err(MergeError::Old);
        }
        self.last_report_at = now;
        if report.sequence == self.sequence {
            return Ok(());
        }
        self.sequence = report.sequence;
        self.is_final = report.is_final;
        let mut before = std::mem::take(&mut self.readings);
        if !report.is_final {
            self.readings = report
                .readings
                .into_iter()
                .map(|mut reading| {
                    if reading.snapshot.fetched_at > now + CLOCK_TOLERANCE {
                        reading.snapshot.fetched_at = now;
                    }
                    let previous = before
                        .iter()
                        .position(|kept| kept.newest.instance == reading.instance)
                        .map(|index| before.swap_remove(index));
                    let usable = if reading.snapshot.usable(now) {
                        Some(reading.clone())
                    } else {
                        previous
                            .and_then(|kept| kept.usable)
                            .filter(|old| old.account_key == reading.account_key)
                            .filter(|old| old.provider_id == reading.provider_id)
                    };
                    Kept {
                        newest: reading,
                        usable,
                    }
                })
                .collect();
        }
        let mut earlier = std::mem::take(&mut self.sources);
        self.sources = report
            .sources
            .into_iter()
            .filter(|source| COST_PROVIDERS.contains(&source.provider_id.as_str()))
            .map(|mut source| {
                if !source.complete && source.daily.is_empty() {
                    if let Some(old) = earlier
                        .iter_mut()
                        .find(|old| old.provider_id == source.provider_id)
                    {
                        source.daily = std::mem::take(&mut old.daily);
                    }
                }
                source
            })
            .collect();
        Ok(())
    }
}
