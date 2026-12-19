use crate::UsageSnapshot;
use crate::hub::ReadingRecord;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageCache {
    snapshots: BTreeMap<String, UsageSnapshot>,
    /// Private notes for the hub, by the same keys. Never part of a snapshot,
    /// because open routes return those.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    records: BTreeMap<String, ReadingRecord>,
}

impl UsageCache {
    pub fn load_optional(path: &Path) -> Result<Self, CacheError> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let text = fs::read_to_string(path).map_err(|source| CacheError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let mut cache: Self = serde_json::from_str(&text).map_err(|source| CacheError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        // A retired provider is never probed again; its last snapshot must not
        // linger beside its replacement's.
        cache
            .snapshots
            .retain(|id, _| crate::config::retired_provider_replacement(id).is_none());
        cache
            .records
            .retain(|id, _| cache.snapshots.contains_key(id));
        Ok(cache)
    }

    pub fn save(&self, path: &Path) -> Result<(), CacheError> {
        let text = serde_json::to_string_pretty(self).map_err(CacheError::Serialize)?;
        crate::storage::write_atomic(path, format!("{text}\n").as_bytes()).map_err(|source| {
            CacheError::Write {
                path: path.to_path_buf(),
                source,
            }
        })
    }

    /// Save a reading with its record. A reading that could not tell whose it
    /// is keeps the known account while the same login is in use.
    pub fn upsert_recorded(&mut self, snapshot: UsageSnapshot, mut record: ReadingRecord) {
        if let Some(previous) = self.records.get(&snapshot.provider_id) {
            record.inherit_account(previous, snapshot.state);
        }
        self.records.insert(snapshot.provider_id.clone(), record);
        self.snapshots
            .insert(snapshot.provider_id.clone(), snapshot);
    }

    pub fn record(&self, provider_id: &str) -> Option<&ReadingRecord> {
        self.records.get(provider_id)
    }

    pub fn upsert(&mut self, snapshot: UsageSnapshot) {
        self.records.remove(&snapshot.provider_id);
        self.snapshots
            .insert(snapshot.provider_id.clone(), snapshot);
    }

    pub fn get(&self, provider_id: &str) -> Option<&UsageSnapshot> {
        self.snapshots.get(provider_id)
    }

    pub fn list(&self) -> Vec<UsageSnapshot> {
        self.snapshots.values().cloned().collect()
    }
}

#[derive(Debug, Error)]
pub enum CacheError {
    #[error("failed to read cache {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to parse cache {path}: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("failed to create cache directory {path}: {source}")]
    CreateDir {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to serialize cache: {0}")]
    Serialize(serde_json::Error),
    #[error("failed to write cache {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_are_private_and_optional() {
        let dir = std::env::temp_dir().join(format!("usagestat-records-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("usage.json");
        let mut cache = UsageCache::default();
        cache.upsert(UsageSnapshot::error("claude", "Claude", "x"));
        cache.save(&path).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("records"));
        let mut cache = UsageCache::load_optional(&path).unwrap();
        assert!(
            cache.record("claude").is_none(),
            "a cache from before the hub"
        );

        let known = ReadingRecord {
            account_key: Some("a".repeat(64)),
            credential: Some("login".into()),
            lines: vec![],
        };
        cache.upsert_recorded(UsageSnapshot::error("claude", "Claude", "x"), known.clone());
        // A probe that timed out reports no login; the account stays known.
        cache.upsert_recorded(
            UsageSnapshot::error("claude", "Claude", "Probe timed out after 12 seconds"),
            ReadingRecord::default(),
        );
        cache.save(&path).unwrap();
        let cache = UsageCache::load_optional(&path).unwrap();
        assert_eq!(cache.record("claude"), Some(&known));
        let public = serde_json::to_string(&cache.list()).unwrap();
        assert!(!public.contains(known.account_key.as_deref().unwrap()));
        fs::remove_dir_all(dir).unwrap();
    }
}
