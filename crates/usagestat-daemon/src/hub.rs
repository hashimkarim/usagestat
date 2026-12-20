//! `/v1/hub/`: the usage of this and other machines, for their owner's computers.
//! `specs/remote-hub/contract.md` owns the format; `usagestat_core::hub` owns
//! the rules. Requests read saved state only and never start a provider check.
use crate::{
    AppState,
    http_request::{Body, Request},
    local_usage::LocalSource,
    local_usage_cache,
};
use chrono::Utc;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use usagestat_core::hub::{
    self, Access, Clients, HubConfig, HubInfo, HubSnapshot, Machine, MergeError, PairAnswer,
    PairError, PairRequest, Peer, REPORT_SCHEMA, Reading, Report,
};
use usagestat_core::{AppConfig, storage::Watched};

const MAX_REPORT_BYTES: u64 = 1024 * 1024;
const MAX_PAIR_BYTES: u64 = 4 * 1024;
const REPORT: &str = "/v1/hub/report";
pub const PAIR: &str = "/v1/hub/pair";
const MAX_ATTEMPTS: u32 = 10;

#[derive(Debug)]
pub struct HubApi {
    clients_file: PathBuf,
    clients: Mutex<Watched<Clients>>,
    /// One file for each machine's record, named by its ID.
    directory: PathBuf,
    config_file: PathBuf,
    settings: Mutex<Settings>,
    /// Whether the daemon's main listener may serve the hub, behind a proxy.
    loopback: bool,
    /// This computer's machine ID, once it was needed.
    id: OnceLock<String>,
    machines: Mutex<BTreeMap<String, Machine>>,
    /// Unknown pairing codes by address in the minute since the instant.
    attempts: Mutex<(Option<Instant>, HashMap<IpAddr, u32>)>,
}

/// What the config says about the hub, read again when the file changes.
#[derive(Debug, Clone)]
struct Settings {
    modified: Option<SystemTime>,
    hub: Result<HubConfig, String>,
    name: String,
}

impl Settings {
    fn new(modified: Option<SystemTime>, config: &AppConfig) -> Self {
        Self {
            modified,
            hub: HubConfig::parse(config.hub.as_ref()),
            name: hub::computer_name(config.sync.as_ref()),
        }
    }
}

/// How a request came in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    /// The daemon's main listener, perhaps from a proxy on this computer.
    Main,
    /// The hub's own port.
    Own,
}

impl HubApi {
    pub fn new(
        clients_file: PathBuf,
        directory: PathBuf,
        config_file: PathBuf,
        config: &AppConfig,
        loopback: bool,
    ) -> Self {
        let machines = load_machines(&directory);
        Self {
            clients_file,
            clients: Mutex::default(),
            directory,
            settings: Mutex::new(Settings::new(modified(&config_file), config)),
            config_file,
            loopback,
            id: OnceLock::new(),
            machines: Mutex::new(machines),
            attempts: Mutex::default(),
        }
    }

    pub fn handles(path: &str) -> bool {
        path == "/v1/hub" || path.starts_with("/v1/hub/")
    }

    /// The hub's clients, or `None` while nobody uses it. Checked every time, so
    /// changes need no restart.
    fn clients(&self) -> Option<Clients> {
        self.saved_clients()
            .filter(|clients| clients.in_use(Utc::now()))
    }

    fn saved_clients(&self) -> Option<Clients> {
        let mut watched = self.clients.lock().unwrap_or_else(|e| e.into_inner());
        match watched.get(&self.clients_file) {
            Ok(clients) => clients,
            Err(error) => {
                log::warn!("hub clients could not be read; the hub is off: {error}");
                None
            }
        }
    }

    pub fn enabled(&self) -> bool {
        self.clients().is_some()
    }

    /// Whether the hub's own port should be open.
    pub fn wanted(&self) -> bool {
        self.clients()
            .is_some_and(|clients| clients.wanted(Utc::now()))
    }

    fn id(&self) -> std::io::Result<String> {
        if let Some(id) = self.id.get() {
            return Ok(id.clone());
        }
        let id = hub::machine_id()?;
        Ok(self.id.get_or_init(|| id).clone())
    }

    fn settings(&self) -> Settings {
        let mut settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        let modified = modified(&self.config_file);
        if modified != settings.modified {
            match AppConfig::load_optional(&self.config_file) {
                Ok(config) => *settings = Settings::new(modified, &config),
                // The poller reports this; keep what worked, as it does.
                Err(_) => settings.modified = modified,
            }
        }
        settings.clone()
    }

    pub fn config(&self) -> Result<HubConfig, String> {
        self.settings().hub
    }

    /// What this hub is called, where it is and who it is.
    fn info(&self, clients: &Clients) -> std::io::Result<HubInfo> {
        let settings = self.settings();
        Ok(HubInfo {
            id: self.id()?,
            // Renaming the hub must not give two computers one name.
            name: hub::unique_name(&settings.name, |name| {
                clients.peers.iter().any(|peer| peer.name == name)
            }),
            version: env!("CARGO_PKG_VERSION").to_string(),
            addresses: settings
                .hub
                .map(|config| config.addresses())
                .unwrap_or_default(),
        })
    }

    pub fn route(
        &self,
        request: &Request,
        state: &Arc<Mutex<AppState>>,
        via: Via,
        from: Option<IpAddr>,
    ) -> String {
        if via == Via::Main && !self.loopback {
            return error(404, "hub_disabled");
        }
        let Some(clients) = self.clients() else {
            return error(404, "hub_disabled");
        };
        if request.path == PAIR {
            return if request.method == "POST" {
                self.pair(&clients, &request.body, from)
            } else {
                error(405, "method_not_allowed")
            };
        }
        let Some(peer) = peer(&clients, request) else {
            return error(401, "invalid_token");
        };
        let (access, method) = match request.path.as_str() {
            "/v1/hub/snapshot" => (Access::Read, "GET"),
            REPORT => (Access::Report, "PUT"),
            _ => return error(404, "not_found"),
        };
        if !peer.may(access) {
            return error(403, "access_denied");
        }
        if request.method != method {
            return error(405, "method_not_allowed");
        }
        match access {
            Access::Read => self.snapshot(peer, &clients, state),
            Access::Report => self.receive(peer, &request.body),
        }
    }

    /// Only a machine's own token may send a large body.
    pub fn body(&self, request: &Request) -> Body {
        if request.path == PAIR {
            return Body::Keep(MAX_PAIR_BYTES);
        }
        let reporting = request.path == REPORT
            && request.method == "PUT"
            && self.clients().is_some_and(|clients| {
                peer(&clients, request).is_some_and(|peer| peer.may(Access::Report))
            });
        if reporting {
            Body::Keep(MAX_REPORT_BYTES)
        } else {
            Body::Discard(MAX_REPORT_BYTES)
        }
    }

    fn pair(&self, clients: &Clients, body: &[u8], from: Option<IpAddr>) -> String {
        let paired = PairRequest::parse(body).and_then(|request| {
            let now = Utc::now();
            let unavailable =
                |problem: std::io::Error| log::warn!("a computer could not be paired: {problem}");
            let Ok(info) = self.info(clients).map_err(unavailable) else {
                return Ok(None);
            };
            // Strangers get their answer from memory, without touching the file.
            clients.clone().pair(&request, &info.id, &info.name, now)?;
            // The file decides: another computer or the CLI may have changed it.
            let paired = Clients::update(&self.clients_file, |clients| {
                clients.pair(&request, &info.id, &info.name, now)
            });
            match paired {
                Ok(paired) => Ok(Some((info, paired?))),
                Err(problem) => {
                    unavailable(problem);
                    Ok(None)
                }
            }
        });
        match paired {
            Ok(Some((info, peer))) => {
                log::info!("{} joined the hub", peer.name);
                response(200, json!(PairAnswer::new(info, peer.name, peer.access)))
            }
            Ok(None) => error(503, "storage_unavailable"),
            Err(PairError::UnknownCode) if self.too_many_attempts(from) => {
                error(429, "too_many_attempts")
            }
            Err(reason) => {
                let (status, code) = reason.answer();
                error(status, code)
            }
        }
    }

    /// Count an unknown code. A known one is never held up: behind a proxy all
    /// computers have one address, and a stranger could otherwise block pairing.
    fn too_many_attempts(&self, from: Option<IpAddr>) -> bool {
        let Some(from) = from else { return false };
        let mut guard = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        let (since, counts) = &mut *guard;
        if since.is_none_or(|since| since.elapsed() >= Duration::from_secs(60))
            || counts.len() >= 1024
        {
            *since = Some(Instant::now());
            counts.clear();
        }
        let count = counts.entry(from).or_default();
        *count = count.saturating_add(1);
        *count > MAX_ATTEMPTS
    }

    fn receive(&self, peer: &Peer, body: &[u8]) -> String {
        let report = match Report::parse(body) {
            Ok(report) => report,
            Err(reason) => {
                log::warn!("hub refused a report from {}: {reason}", peer.name);
                return error(400, "invalid_report");
            }
        };
        let now = Utc::now();
        let mut machines = self.machines.lock().unwrap_or_else(|e| e.into_inner());
        let mut machine = machines
            .get(&peer.id)
            .cloned()
            .unwrap_or_else(|| Machine::new(&peer.id, now));
        match machine.receive(report, peer.token_id(), now) {
            Ok(()) => {}
            Err(MergeError::Old) => return error(409, "old_report"),
            Err(MergeError::SignedOff) => return error(401, "invalid_token"),
        }
        // Accepted only once it is on disk, so a restart cannot lose it.
        if let Err(reason) = save(&self.directory, &machine) {
            log::warn!("hub report from {} could not be saved: {reason}", peer.name);
            return error(503, "storage_unavailable");
        }
        machines.insert(peer.id.clone(), machine);
        no_content()
    }

    fn snapshot(&self, peer: &Peer, clients: &Clients, state: &Arc<Mutex<AppState>>) -> String {
        let now = Utc::now();
        let info = match self.info(clients) {
            Ok(info) => info,
            Err(problem) => {
                log::warn!("the hub has no identity: {problem}");
                return error(503, "storage_unavailable");
            }
        };
        let (own, order) = {
            let guard = state.lock().expect("app state poisoned");
            let mut order: Vec<String> = Vec::new();
            for provider in &guard.providers {
                let id = base_id(provider);
                if !order.iter().any(|known| known == id) {
                    order.push(id.to_string());
                }
            }
            (collects(&guard).then(|| own_usage(&guard)), order)
        };
        let mut machines = self.machines.lock().unwrap_or_else(|e| e.into_inner());
        if machines
            .get(&peer.id)
            .is_some_and(|machine| machine.signed_off(peer.token_id()))
        {
            return error(401, "invalid_token");
        }
        self.forget_removed(&mut machines, &info.id);
        let collects = own.is_some();
        if let Some(own) = own {
            merge_own(&mut machines, &info.id, own, now);
        }
        let all: Vec<Machine> = machines
            .values()
            .filter(|machine| collects || machine.id != info.id)
            .cloned()
            .collect();
        drop(machines);
        let names = clients
            .peers
            .iter()
            .map(|peer| (peer.id.clone(), peer.name.clone()))
            .collect();
        let hub = hub::Hub {
            info,
            names: &names,
            provider_order: &order,
        };
        response(200, json!(hub::snapshot(&all, &hub, now)))
    }

    /// Delete what removed machines reported, also when nobody asks the hub for
    /// anything any more.
    pub fn tidy(&self) {
        // Not a hub: nothing to delete, and no need for a machine ID yet.
        if self.saved_clients().is_none() {
            return;
        }
        if let Ok(id) = self.id() {
            let mut machines = self.machines.lock().unwrap_or_else(|e| e.into_inner());
            self.forget_removed(&mut machines, &id);
        }
    }

    /// Removing a machine removes what it reported. Reads the clients while the
    /// machines are locked, so one that has just joined is never taken for removed.
    fn forget_removed(&self, machines: &mut BTreeMap<String, Machine>, own_id: &str) {
        let Some(clients) = self.saved_clients() else {
            return;
        };
        machines.retain(|id, _| {
            let known = id == own_id || clients.peers.iter().any(|peer| peer.id == *id);
            if !known && let Err(error) = std::fs::remove_file(record_path(&self.directory, id)) {
                log::warn!("hub record of {id} could not be deleted: {error}");
            }
            known
        });
    }

    /// After each provider cycle, keep this machine's own record. It remembers
    /// the last good limits while a provider fails, also across a restart.
    pub fn record_own(&self, state: &Arc<Mutex<AppState>>) {
        if !self.enabled() {
            return;
        }
        let own = {
            let guard = state.lock().expect("app state poisoned");
            if !collects(&guard) {
                return;
            }
            own_usage(&guard)
        };
        let id = match self.id() {
            Ok(id) => id,
            Err(error) => {
                log::warn!("the hub has no identity: {error}");
                return;
            }
        };
        let mut machines = self.machines.lock().unwrap_or_else(|e| e.into_inner());
        merge_own(&mut machines, &id, own, Utc::now());
        if let Err(error) = save(&self.directory, &machines[&id]) {
            log::warn!("hub record could not be saved: {error}");
        }
    }
}

pub fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Whether this daemon collects usage itself. A hub need not.
fn collects(state: &AppState) -> bool {
    state.providers.iter().any(|provider| provider.enabled)
}

fn peer<'a>(clients: &'a Clients, request: &Request) -> Option<&'a Peer> {
    let (scheme, token) = request.header("authorization")?.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| clients.authenticate(token.trim()))?
}

fn record_path(directory: &Path, id: &str) -> PathBuf {
    directory.join(format!("{id}.json"))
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
    usagestat_core::storage::write_atomic(&record_path(directory, &machine.id), text.as_bytes())
}

fn merge_own(
    machines: &mut BTreeMap<String, Machine>,
    id: &str,
    mut own: Report,
    now: chrono::DateTime<Utc>,
) {
    let machine = machines
        .entry(id.to_string())
        .or_insert_with(|| Machine::new(id, now));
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

/// The answer to a hub request that could not be read.
pub fn unreadable(path: Option<&str>) -> String {
    error(
        400,
        match path {
            Some(REPORT) => "invalid_report",
            Some(PAIR) => "invalid_pairing",
            _ => "invalid_request",
        },
    )
}

fn no_content() -> String {
    "HTTP/1.1 204 No Content\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n".into()
}

/// Never sends CORS headers: no website may read these routes.
fn response(status: u16, body: serde_json::Value) -> String {
    crate::run_usage::response(status, body)
}
