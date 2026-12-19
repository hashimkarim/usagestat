//! `/v1/hub/`: this machine's usage for clients on other machines.
//! `specs/remote-hub/contract.md` owns the format; `usagestat_core::hub` owns
//! the rules. Requests read saved state only and never start a provider check.
use crate::{AppState, http_request::Request, local_usage::LocalSource, local_usage_cache};
use chrono::Utc;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use usagestat_core::hub::{
    self, Clients, HUB_MACHINE, HubSnapshot, Machine, REPORT_SCHEMA, Reading, Report, Role,
};

#[derive(Debug)]
pub struct HubApi {
    clients: PathBuf,
    /// One file for each machine's record.
    directory: PathBuf,
    loopback: bool,
    machines: Mutex<BTreeMap<String, Machine>>,
}

impl HubApi {
    pub fn new(clients: PathBuf, directory: PathBuf, loopback: bool) -> Self {
        let machines = load_machines(&directory);
        Self {
            clients,
            directory,
            loopback,
            machines: Mutex::new(machines),
        }
    }

    pub fn handles(path: &str) -> bool {
        path == "/v1/hub" || path.starts_with("/v1/hub/")
    }

    /// The clients allowed in right now, or `None` while the hub is off. Read
    /// every time, so adding and removing tokens needs no restart.
    fn clients(&self) -> Option<Clients> {
        if !self.loopback {
            return None;
        }
        match Clients::load(&self.clients) {
            Ok(clients) if clients.clients.is_empty() => None,
            Ok(clients) => Some(clients),
            Err(error) => {
                log::warn!("hub clients could not be read; the hub is off: {error}");
                None
            }
        }
    }

    pub fn enabled(&self) -> bool {
        self.clients().is_some()
    }

    pub fn route(&self, request: &Request, state: &Arc<Mutex<AppState>>) -> String {
        let Some(clients) = self.clients() else {
            return error(404, "hub_disabled");
        };
        let client = request
            .header("authorization")
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .and_then(|(_, token)| clients.authenticate(token.trim()));
        let Some(client) = client else {
            return error(401, "invalid_token");
        };
        let (role, method) = match request.path.as_str() {
            "/v1/hub/snapshot" => (Role::Read, "GET"),
            _ => return error(404, "not_found"),
        };
        if client.role != role {
            return error(403, "wrong_role");
        }
        if request.method != method {
            return error(405, "method_not_allowed");
        }
        self.snapshot(state)
    }

    fn snapshot(&self, state: &Arc<Mutex<AppState>>) -> String {
        let now = Utc::now();
        let (own, order, name) = {
            let guard = state.lock().expect("app state poisoned");
            let mut order: Vec<String> = Vec::new();
            for provider in &guard.providers {
                let id = base_id(provider);
                if !order.iter().any(|known| known == id) {
                    order.push(id.to_string());
                }
            }
            let name = guard.sync.clone().unwrap_or_default().machine_name();
            (own_usage(&guard), order, name)
        };
        let mut machines = self.machines.lock().unwrap_or_else(|e| e.into_inner());
        merge_own(&mut machines, own, now);
        let all: Vec<Machine> = machines.values().cloned().collect();
        drop(machines);
        let hub = hub::Hub {
            name: &name,
            version: env!("CARGO_PKG_VERSION"),
            provider_order: &order,
        };
        response(200, json!(hub::snapshot(&all, &hub, now)))
    }

    /// After each provider cycle, keep this machine's own record. It remembers
    /// the last good limits while a provider fails, also across a restart.
    pub fn record_own(&self, state: &Arc<Mutex<AppState>>) {
        if !self.enabled() {
            return;
        }
        let own = own_usage(&state.lock().expect("app state poisoned"));
        let mut machines = self.machines.lock().unwrap_or_else(|e| e.into_inner());
        merge_own(&mut machines, own, Utc::now());
        if let Err(error) = save(&self.directory, &machines[HUB_MACHINE]) {
            log::warn!("hub record could not be saved: {error}");
        }
    }
}

fn load_machines(directory: &Path) -> BTreeMap<String, Machine> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return BTreeMap::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "json"))
        .filter_map(|path| {
            let record = usagestat_core::storage::read_private(&path)
                .map_err(|error| error.to_string())
                .and_then(|text| {
                    serde_json::from_str::<Machine>(&text).map_err(|error| error.to_string())
                });
            match record {
                Ok(machine)
                    if path
                        .file_stem()
                        .is_some_and(|stem| stem == machine.id.as_str()) =>
                {
                    Some((machine.id.clone(), machine))
                }
                Ok(_) => None,
                Err(error) => {
                    log::warn!("hub record {} is ignored: {error}", path.display());
                    None
                }
            }
        })
        .collect()
}

fn save(directory: &Path, machine: &Machine) -> std::io::Result<()> {
    let text = serde_json::to_string(machine).map_err(std::io::Error::other)?;
    usagestat_core::storage::write_atomic(
        &directory.join(format!("{}.json", machine.id)),
        text.as_bytes(),
    )
}

fn merge_own(
    machines: &mut BTreeMap<String, Machine>,
    mut own: Report,
    now: chrono::DateTime<Utc>,
) {
    let machine = machines
        .entry(HUB_MACHINE.to_string())
        .or_insert_with(|| Machine::new(HUB_MACHINE, now));
    own.sequence = machine.next_sequence(now);
    // Cannot be old: the sequence was just raised above the last one.
    let _ = machine.merge(own, now);
}

fn base_id(provider: &usagestat_core::ProviderSummary) -> &str {
    provider.plugin_id.as_deref().unwrap_or(&provider.id)
}

/// Enabled providers whose logs this daemon reads, each once. Several named
/// instances of a provider share its logs.
pub fn log_sources(state: &AppState) -> BTreeSet<&'static str> {
    state
        .providers
        .iter()
        .filter(|provider| provider.enabled)
        .filter_map(|provider| LocalSource::from_provider_id(base_id(provider)))
        .map(LocalSource::id)
        .collect()
}

/// Everything this machine itself has measured, from saved state. The caller
/// sets the sequence.
pub fn own_usage(state: &AppState) -> Report {
    let readings = state
        .providers
        .iter()
        .filter(|provider| provider.enabled)
        .filter_map(|provider| {
            let snapshot = state.cache.get(&provider.id)?;
            let record = state
                .cache
                .record(&provider.id)
                .cloned()
                .unwrap_or_default();
            Some(Reading {
                instance: hub::instance_id(&provider.id),
                provider_id: base_id(provider).to_string(),
                display_name: provider.name.clone(),
                account_key: record.account_key.clone(),
                status_page_url: hub::https_url(provider.status_page_url.as_deref()),
                usage_dashboard_url: hub::https_url(provider.usage_dashboard_url.as_deref()),
                snapshot: HubSnapshot::new(snapshot, &record, base_id(provider)),
            })
        })
        .collect();
    Report {
        schema: REPORT_SCHEMA.to_string(),
        sequence: 0,
        version: env!("CARGO_PKG_VERSION").to_string(),
        is_final: false,
        readings,
        sources: log_sources(state)
            .into_iter()
            .map(local_usage_cache::hub_source)
            .collect(),
    }
}

pub fn error(status: u16, code: &str) -> String {
    response(status, json!({ "error": code }))
}

/// Never sends CORS headers: no website may read these routes.
fn response(status: u16, body: serde_json::Value) -> String {
    crate::run_usage::response(status, body)
}
