use crate::hooks::HookConfig;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default = "default_refresh_sec")]
    pub refresh_sec: u64,
    #[serde(default)]
    pub plugin_dirs: Vec<PathBuf>,
    #[serde(default, deserialize_with = "deserialize_providers")]
    pub providers: Vec<ProviderConfig>,
    /// Event hooks run by the daemon. See `crate::hooks`.
    #[serde(
        default,
        deserialize_with = "crate::hooks::deserialize_hooks",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub hooks: Vec<HookConfig>,
    /// Optional monthly budgets for local agent usage. See `crate::budgets`.
    #[serde(
        default,
        deserialize_with = "crate::budgets::deserialize_budgets",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub budgets: Vec<crate::budgets::BudgetConfig>,
    /// Optional shared folder for multi-machine totals. See `crate::sync`.
    #[serde(
        default,
        deserialize_with = "crate::sync::deserialize_sync",
        skip_serializing_if = "Option::is_none"
    )]
    pub sync: Option<crate::sync::SyncConfig>,
    /// Optional settings of this machine's hub, checked by `hub::HubConfig::parse`
    /// so that a mistake there does not stop the daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub: Option<toml::Value>,
    /// Daily download of newer model prices. Unset means on; `false` keeps
    /// only the prices bundled with this release and any local override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing_updates: Option<bool>,
    /// Daily download of newer provider icons. Unset means on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_updates: Option<bool>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            refresh_sec: default_refresh_sec(),
            plugin_dirs: Vec::new(),
            providers: Vec::new(),
            hooks: Vec::new(),
            budgets: Vec::new(),
            sync: None,
            hub: None,
            pricing_updates: None,
            icon_updates: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConfig {
    /// Provider plugin id, such as `claude` or `codex`.
    pub id: String,
    /// Stable instance id for multiple configured instances of the same provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    /// Optional parent/group id for child sources shown under one provider tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_parent: Option<String>,
    /// User-facing label override for this provider instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Preferred source mode: auto, web, cli, oauth, api, local, custom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ProviderSource>,
    /// Command used by custom command-backed providers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_command: Option<String>,
    /// Common credential/settings fields used by provider preference pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookie_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    /// Provider-specific settings. Prefer this for new fields instead of widening
    /// the top-level schema for every provider-specific preference.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ProviderSource {
    Auto,
    Web,
    Cli,
    Oauth,
    Api,
    Local,
    Custom,
}

impl ProviderSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProviderSource::Auto => "auto",
            ProviderSource::Web => "web",
            ProviderSource::Cli => "cli",
            ProviderSource::Oauth => "oauth",
            ProviderSource::Api => "api",
            ProviderSource::Local => "local",
            ProviderSource::Custom => "custom",
        }
    }
}

impl AppConfig {
    pub fn load_optional(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let text = fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        toml::from_str(&text).map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })
    }

    pub fn is_enabled(&self, provider_id: &str, enabled_by_default: bool) -> bool {
        self.providers
            .iter()
            .find(|provider| provider.id == provider_id)
            .map(|provider| provider.enabled)
            .unwrap_or(enabled_by_default)
    }

    pub fn source_mode(&self, provider_id: &str) -> &str {
        self.providers
            .iter()
            .find(|p| p.id == provider_id)
            .and_then(|p| p.source.as_ref())
            .map(|s| s.as_str())
            .unwrap_or("auto")
    }

    pub fn provider_config(&self, provider_id: &str) -> Option<&ProviderConfig> {
        self.providers.iter().find(|p| p.id == provider_id)
    }
}

/// Provider ids that were merged into another provider. Saved configuration,
/// cached snapshots and stale installed plugin directories that still name a
/// retired id resolve to its replacement instead.
pub const RETIRED_PROVIDER_IDS: &[(&str, &str)] = &[
    // Antigravity reads quota only through the official `agy` CLI; the
    // separate CLI-token and IDE language-server providers were removed.
    ("antigravity-cli", "antigravity"),
    ("antigravity-ide", "antigravity"),
];

/// The replacement for a retired provider id, if `id` is retired.
pub fn retired_provider_replacement(id: &str) -> Option<&'static str> {
    RETIRED_PROVIDER_IDS
        .iter()
        .find(|(retired, _)| *retired == id)
        .map(|(_, replacement)| *replacement)
}

fn deserialize_providers<'de, D>(deserializer: D) -> Result<Vec<ProviderConfig>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    canonical_provider_entries(Vec::<toml::Value>::deserialize(deserializer)?)
        .into_iter()
        .map(|entry| entry.try_into().map_err(D::Error::custom))
        .collect()
}

/// Rename saved `[[providers]]` entries that name a retired provider. An
/// entry already saved under the replacement id wins; otherwise the first
/// enabled retired entry (or the first one) takes its place, so a user who
/// enabled any of the merged providers keeps exactly one card. Named instances
/// keep their instance ids. The replacement offers only its CLI source, so the
/// merged providers' `oauth` and `local` sources fall back to automatic.
pub fn canonical_provider_entries(entries: Vec<toml::Value>) -> Vec<toml::Value> {
    let id = |entry: &toml::Value| {
        entry
            .get("id")
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
    };
    let shared = |entry: &toml::Value| entry.get("instanceId").is_none();
    let enabled =
        |entry: &toml::Value| entry.get("enabled").and_then(toml::Value::as_bool) != Some(false);
    let mut chosen: BTreeMap<&'static str, usize> = BTreeMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some(replacement) = id(entry).and_then(|id| retired_provider_replacement(&id)) else {
            continue;
        };
        if !shared(entry)
            || entries
                .iter()
                .any(|e| shared(e) && id(e).as_deref() == Some(replacement))
        {
            continue;
        }
        let current = chosen.get(replacement).map(|&i| &entries[i]);
        if current.is_none_or(|current| !enabled(current) && enabled(entry)) {
            chosen.insert(replacement, index);
        }
    }
    entries
        .into_iter()
        .enumerate()
        .filter_map(|(index, mut entry)| {
            let replacement = id(&entry).and_then(|id| retired_provider_replacement(&id));
            if let Some(replacement) = replacement {
                if shared(&entry) && chosen.get(replacement) != Some(&index) {
                    return None;
                }
            }
            let merged = replacement.is_some()
                || id(&entry).is_some_and(|id| RETIRED_PROVIDER_IDS.iter().any(|(_, r)| *r == id));
            if let (true, Some(table)) = (merged, entry.as_table_mut()) {
                if let Some(replacement) = replacement {
                    table.insert("id".into(), replacement.into());
                }
                if matches!(
                    table.get("source").and_then(toml::Value::as_str),
                    Some("oauth" | "local")
                ) {
                    table.remove("source");
                }
            }
            Some(entry)
        })
        .collect()
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to parse config {path}: {source}")]
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
}

fn default_refresh_sec() -> u64 {
    60
}

fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(text: &str) -> Vec<(String, bool, Option<&'static str>)> {
        let config: AppConfig = toml::from_str(text).unwrap();
        config
            .providers
            .into_iter()
            .map(|p| {
                (
                    p.id,
                    p.enabled,
                    p.source.as_ref().map(ProviderSource::as_str),
                )
            })
            .collect()
    }

    #[test]
    fn retired_antigravity_ids_resolve_to_one_antigravity_entry() {
        assert_eq!(
            entries(
                "[[providers]]\nid='antigravity-cli'\nsource='oauth'\n[[providers]]\nid='codex'"
            ),
            [
                ("antigravity".into(), true, None),
                ("codex".into(), true, None)
            ]
        );
        // The first enabled retired entry survives when no canonical entry exists.
        assert_eq!(
            entries(
                "[[providers]]\nid='antigravity-ide'\nenabled=false\n[[providers]]\nid='antigravity-cli'"
            ),
            [("antigravity".into(), true, None)]
        );
        // An entry already saved as `antigravity` wins over retired ones.
        assert_eq!(
            entries(
                "[[providers]]\nid='antigravity-cli'\n[[providers]]\nid='antigravity'\nenabled=false"
            ),
            [("antigravity".into(), false, None)]
        );
        assert_eq!(
            entries("[[providers]]\nid='antigravity-ide'\nsource='auto'"),
            [("antigravity".into(), true, Some("auto"))]
        );
        // The old antigravity manifest offered oauth and local; it is CLI-only now.
        assert_eq!(
            entries(
                "[[providers]]\nid='antigravity'\nsource='local'\n[[providers]]\nid='claude'\nsource='oauth'"
            ),
            [
                ("antigravity".into(), true, None),
                ("claude".into(), true, Some("oauth"))
            ]
        );
    }

    #[test]
    fn retired_provider_instances_keep_their_instance_ids() {
        let config: AppConfig =
            toml::from_str("[[providers]]\nid='antigravity-cli'\ninstanceId='work'").unwrap();
        assert_eq!(config.providers[0].id, "antigravity");
        assert_eq!(config.providers[0].instance_id.as_deref(), Some("work"));
    }
}
