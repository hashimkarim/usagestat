use usagestat_core::{
    AppConfig, LoadedProvider, MetricLine, NormalizedMetrics, ProgressFormat, ProviderSummary,
    UsageCache, UsageSnapshot, paths, usage_daily,
};

const DASHBOARD_HTML: &str = include_str!("dashboard.html");
const DASHBOARD_TRENDS_JS: &str = include_str!("dashboard-trends.js");
const DASHBOARD_SETTINGS_JS: &str = include_str!("dashboard-settings.js");
const DASHBOARD_PROJECTS_JS: &str = include_str!("dashboard-projects.js");
const DASHBOARD_BACKEND_JS: &str = include_str!("dashboard-backend.js");
use anyhow::{Context, Result};
use chrono::Utc;
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};
use std::collections::HashMap;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use usagestat_plugins::{discover_providers, probe_provider_recorded};

mod amp_usage;
mod cliproxy;
mod codex_usage;
mod control;
mod gemini_usage;
mod history;
mod hooks;
mod http_request;
mod hub;
mod hub_listener;
mod hub_reporter;
mod icon_catalog;
mod local_usage;
mod local_usage_cache;
mod pricing;
mod prometheus;
mod run_usage;
mod settings;
mod status_monitor;
mod sync;
#[cfg(unix)]
mod upgrade;
use usagestat_core::usage_daily::UsageModelDaily as ModelAggregate;

#[derive(Debug, Parser)]
#[command(name = "usagestatd", version)]
#[command(about = "Local agent usage polling daemon")]
struct Cli {
    /// Run the saved per-user service configuration.
    #[arg(long, value_name = "PATH")]
    service_settings: Option<PathBuf>,

    #[arg(long, default_value = "127.0.0.1:6736")]
    bind: String,

    #[arg(long)]
    refresh_sec: Option<u64>,

    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,

    #[arg(long = "plugin-dir", value_name = "DIR")]
    plugin_dirs: Vec<PathBuf>,

    /// Enable the T3 Code / CLIProxyAPI quota endpoint using a key file.
    /// Alternatively, set USAGESTAT_MANAGEMENT_KEY.
    #[arg(long, value_name = "PATH")]
    management_key_file: Option<PathBuf>,

    /// Separate credential for authenticated lifecycle control.
    #[arg(long, value_name = "PATH")]
    control_key_file: Option<PathBuf>,

    /// Enable authenticated SDK run ingestion using a private JSON configuration.
    #[arg(long, value_name = "PATH")]
    run_usage_config: Option<PathBuf>,

    /// Ingestion-only mode: do not discover or probe provider credentials.
    #[arg(long)]
    no_poll: bool,
}

#[derive(Debug, Default)]
struct AppState {
    cache: UsageCache,
    providers: Vec<ProviderSummary>,
    identity: Option<JsonValue>,
    control: control::ControlApi,
    settings: Option<Arc<settings::SettingsApi>>,
    status: status_monitor::StatusMonitor,
    /// `[sync]` from the last loaded config; `/v1/machines` reads it.
    sync: Option<usagestat_core::sync::SyncConfig>,
    hub: Option<Arc<hub::HubApi>>,
    /// Every enabled provider has been checked once since the daemon started.
    polled: bool,
}

fn main() -> Result<()> {
    // Kept for an in-place restart after an upgrade, before the settings
    // below edit this process's environment.
    let launch_args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let launch_env: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().collect();
    let mut cli = Cli::parse();
    let mut owner = None;
    let mut installed_binary = None;
    if let Some(path) = &cli.service_settings {
        use usagestat_core::daemon_settings::{DaemonSettings, T3Mode};
        let settings = DaemonSettings::load(path)?.context("daemon settings are missing")?;
        let installation = settings
            .installation
            .context("daemon installation is not configured")?;
        cli.bind = installation.bind.to_string();
        cli.config = Some(installation.config);
        cli.plugin_dirs = installation.plugin_dirs;
        cli.management_key_file =
            (settings.t3_mode == T3Mode::Auto).then_some(installation.management_key_file);
        cli.control_key_file = Some(installation.control_key_file);
        owner = Some(installation.owner);
        installed_binary = Some(installation.binary);
        // This is the binary's single-threaded entry, before logging, signals,
        // HTTP clients or provider workers can read environment variables.
        unsafe {
            std::env::remove_var("USAGESTAT_MANAGEMENT_KEY");
            for (name, value) in installation.environment {
                if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
                    anyhow::bail!("invalid environment entry in daemon settings");
                }
                if name != "USAGESTAT_MANAGEMENT_KEY" {
                    std::env::set_var(name, value);
                }
            }
        }
    }
    env_logger::init();
    let shutdown = usagestat_core::signals::register()?;
    let control = control::ControlApi::load(cli.control_key_file.as_deref(), shutdown.clone())?;
    let management = cliproxy::ManagementApi::load(cli.management_key_file.as_deref())?;
    let run_usage = cli
        .run_usage_config
        .as_deref()
        .map(run_usage::RunUsageApi::load)
        .transpose()?
        .map(Arc::new);
    let config_path = match cli.config.clone() {
        Some(path) => path,
        None => paths::config_file()?,
    };
    let config = AppConfig::load_optional(&config_path)
        .with_context(|| format!("load config {}", config_path.display()))?;
    let plugin_dirs = paths::plugin_dirs(&config, &cli.plugin_dirs)?;
    let cache_path = paths::cache_file()?;
    let _profile_lock = usagestat_core::storage::exclusive_lock(
        &paths::data_dir()?.join("daemon.lock"),
    )
    .context(
        "acquire daemon profile lock; stop its existing daemon or choose another data directory",
    )?;
    let history_path = paths::data_dir()?.join("history.jsonl");
    let cache = UsageCache::load_optional(&cache_path)
        .with_context(|| format!("load cache {}", cache_path.display()))?;

    // Saved downloaded and override prices apply before anything is priced.
    pricing::reload();
    let pricing_updates = config.pricing_updates != Some(false);
    icon_catalog::load();
    let icon_updates = config.icon_updates != Some(false);
    // Repairs saved counters only; this also applies to ingestion-only previews.
    if let Err(error) = usagestat_core::usage_daily::backfill_api_estimates(pricing::backfill_daily)
    {
        log::warn!("retained estimate backfill failed: {error}");
    }

    let state = Arc::new(Mutex::new(AppState {
        cache,
        providers: if cli.no_poll {
            Vec::new()
        } else {
            provider_summaries(&discover_providers(&plugin_dirs), &config)
        },
        identity: Some(json!({
            "application": "usagestat", "version": env!("CARGO_PKG_VERSION"),
            "pid": std::process::id(), "profile": paths::app_dir_name(), "owner": owner,
        })),
        control,
        settings: None,
        status: status_monitor::StatusMonitor::default(),
        sync: config.sync.clone(),
        hub: None,
        polled: false,
    }));
    let refresh_flag = Arc::new(AtomicBool::new(false));

    // A conflicting listener must fail before any provider is started.
    let listener =
        TcpListener::bind(&cli.bind).with_context(|| format!("bind daemon at {}", cli.bind))?;
    if run_usage.is_some() && !listener.local_addr()?.ip().is_loopback() {
        anyhow::bail!(
            "run usage ingestion requires a loopback listener; use a verified HTTPS reverse proxy for remote access"
        );
    }
    if !cli.no_poll && listener.local_addr()?.ip().is_loopback() {
        state.lock().expect("app state poisoned").settings =
            Some(Arc::new(settings::SettingsApi::new(
                config_path.clone(),
                cli.plugin_dirs.clone(),
                cli.refresh_sec,
                listener.local_addr()?,
            )?));
    }
    state.lock().expect("app state poisoned").hub = Some(Arc::new(hub::HubApi::new(
        paths::hub_clients_file()?,
        paths::data_dir()?.join("hub"),
        config_path.clone(),
        &config,
        listener.local_addr()?.ip().is_loopback(),
    )));
    hub_listener::start(Arc::clone(&state), Arc::clone(&shutdown));
    let ingestion_worker = run_usage
        .as_ref()
        .map(|api| api.start(Arc::clone(&shutdown)));
    let poller = (!cli.no_poll).then(|| {
        start_poller(
            Arc::clone(&state),
            Arc::clone(&refresh_flag),
            config,
            plugin_dirs,
            cache_path,
            history_path,
            config_path,
            cli.plugin_dirs.clone(),
            cli.refresh_sec,
            Arc::clone(&shutdown),
        )
    });
    // Build daily model history away from the HTTP/UI path. Per-file caches
    // survive restarts; subsequent passes only parse changed transcripts.
    // Ingestion-only services (--no-poll) never read provider logs.
    // Only service daemons follow upgrades; one-off and development runs do not.
    let restart = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    if let Some(path) = installed_binary.clone() {
        upgrade::start(path, Arc::clone(&shutdown), Arc::clone(&restart));
    }
    if !cli.no_poll {
        // Plugins read the summarizer's results instead of running ccusage.
        usagestat_plugins::register_local_usage_daily(local_usage_cache::plugin_daily);
        start_usage_summarizer(Arc::clone(&state), Arc::clone(&shutdown));
        if pricing_updates {
            pricing::start_updates(Arc::clone(&shutdown));
        }
        if icon_updates {
            icon_catalog::start_updates(Arc::clone(&shutdown));
        }
        start_status_poller(Arc::clone(&state), Arc::clone(&shutdown));
        hub_reporter::start(Arc::clone(&state), Arc::clone(&shutdown));
    }
    let result = serve(
        listener,
        state,
        refresh_flag,
        Arc::new(management),
        run_usage,
        Arc::clone(&shutdown),
    );
    shutdown.store(true, Ordering::SeqCst);
    // Bound service cleanup, not agent execution. A forward attempt interrupted
    // at process exit remains pending and is deduplicated on restart.
    let deadline = Instant::now() + Duration::from_secs(3);
    for (name, worker) in [("provider", poller), ("run usage", ingestion_worker)] {
        if let Some(worker) = worker {
            while !worker.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            if worker.is_finished() {
                let _ = worker.join();
            } else {
                log::warn!("{name} transport did not finish within the shutdown deadline");
            }
        }
    }
    #[cfg(unix)]
    if result.is_ok()
        && restart.load(Ordering::SeqCst)
        && let Some(path) = installed_binary
    {
        drop(_profile_lock);
        let error = upgrade::exec(&path, &launch_args, &launch_env);
        // Exit non-zero so the service manager restarts the daemon instead.
        anyhow::bail!("restart into upgraded daemon {}: {error}", path.display());
    }
    #[cfg(not(unix))]
    let _ = (launch_args, launch_env, restart, installed_binary);
    result
}

fn start_usage_summarizer(state: Arc<Mutex<AppState>>, shutdown: Arc<AtomicBool>) {
    thread::spawn(move || {
        while !shutdown.load(Ordering::Relaxed) {
            let providers = hub::log_sources(&state.lock().expect("app state poisoned"));
            for provider in &providers {
                if shutdown.load(Ordering::Relaxed) {
                    return;
                }
                if let Err(error) = local_usage_cache::report(provider, "daily") {
                    log::warn!("local daily summarization for {provider} failed: {error}");
                    local_usage_cache::mark_incomplete(provider);
                }
            }
            for _ in 0..if providers.is_empty() { 1 } else { 60 } {
                if shutdown.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_secs(1));
            }
        }
    });
}

/// Polls public incident status for enabled providers' Statuspage sites.
/// Detached like the summarizer so a slow status host never delays shutdown.
fn start_status_poller(state: Arc<Mutex<AppState>>, shutdown: Arc<AtomicBool>) {
    if !state.lock().expect("app state poisoned").status.enabled() {
        return;
    }
    let Some(client) = status_monitor::client() else {
        log::warn!("provider status client is unavailable; incident status is disabled");
        return;
    };
    thread::spawn(move || {
        while !shutdown.load(Ordering::Relaxed) {
            let due = {
                let mut guard = state.lock().expect("app state poisoned");
                let wanted = guard.status.wanted_origins(&guard.providers);
                guard.status.due(&wanted, Utc::now())
            };
            for origin in due {
                if shutdown.load(Ordering::Relaxed) {
                    return;
                }
                // Never hold the state lock across the request.
                let result = status_monitor::fetch(&client, origin);
                if let Err(error) = &result {
                    log::debug!("provider status {origin} unavailable: {error}");
                }
                state
                    .lock()
                    .expect("app state poisoned")
                    .status
                    .record(origin, result, Utc::now());
            }
            for _ in 0..30 {
                if shutdown.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_secs(1));
            }
        }
    });
}

fn start_poller(
    state: Arc<Mutex<AppState>>,
    refresh_flag: Arc<AtomicBool>,
    mut config: AppConfig,
    plugin_dirs: Vec<PathBuf>,
    cache_path: PathBuf,
    history_path: PathBuf,
    config_path: PathBuf,
    plugin_overrides: Vec<PathBuf>,
    refresh_override: Option<u64>,
    shutdown: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut hooks = hooks::Hooks::new();
        let mut sync_publisher = sync::Publisher::default();
        while !shutdown.load(Ordering::SeqCst) {
            // Only POST /v1/refresh (the dashboard and client refresh buttons) sets
            // the flag, so a cycle it starts is a refresh the user asked for.
            let trigger = if refresh_flag.swap(false, Ordering::AcqRel) {
                usagestat_core::ProbeTrigger::Manual
            } else {
                usagestat_core::ProbeTrigger::Scheduled
            };
            let config_modified = std::fs::metadata(&config_path)
                .and_then(|m| m.modified())
                .ok();
            match AppConfig::load_optional(&config_path) {
                Ok(updated) => config = updated,
                Err(_) => log::warn!(
                    "provider configuration could not be reloaded; retaining the last valid configuration"
                ),
            }
            hooks.sync(&config.hooks);
            let current_dirs = paths::plugin_dirs(&config, &plugin_overrides)
                .unwrap_or_else(|_| plugin_dirs.clone());
            let mut providers = discover_providers(&current_dirs);
            sort_providers(&mut providers, &config);
            let summaries = provider_summaries(&providers, &config);
            {
                let mut guard = state.lock().expect("app state poisoned");
                guard.providers = summaries;
                guard.sync = config.sync.clone();
            }

            for (provider, configured) in collection_targets(&providers, &config) {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                if refresh_flag.load(Ordering::Acquire) {
                    break;
                }
                if configured.map_or(provider.manifest.enabled_by_default, |p| p.enabled) {
                    let source = configured
                        .and_then(|p| p.source.as_ref())
                        .map_or("auto", |s| s.as_str());
                    let token = usagestat_core::process::CancellationToken::with_interrupt(Some(
                        Arc::clone(&shutdown),
                    ));
                    let (snapshot, reading) =
                        usagestat_core::process::with_cancellation(token, || {
                            probe_provider_recorded(provider, source, configured, trigger)
                        });
                    if shutdown.load(Ordering::SeqCst) {
                        break;
                    }
                    // Hooks only see fresh probes; delivery runs on worker threads.
                    hooks.observe(&provider.manifest.id, &snapshot, Utc::now());
                    let record = history_record_from_snapshot(&snapshot);
                    let mut guard = state.lock().expect("app state poisoned");
                    guard.cache.upsert_recorded(snapshot, reading);
                    if let Err(e) = guard.cache.save(&cache_path) {
                        log::warn!("failed to save usage cache: {e}");
                    }
                    if let Err(e) = append_history_record(&history_path, &record) {
                        log::warn!("failed to append usage history: {e}");
                    }
                }
            }

            let hub = {
                let mut guard = state.lock().expect("app state poisoned");
                guard.polled = true;
                guard.hub.clone()
            };
            if let Some(hub) = hub {
                hub.record_own(&state);
            }

            // Off unless [sync] names a shared folder.
            sync_publisher.tick(config.sync.as_ref());

            // Budgets read local logs only when a hook subscribes to them.
            if !config.budgets.is_empty() && hooks.wants_budgets() {
                let now = Utc::now();
                hooks.observe_budgets(&budget_spend(&config.budgets, now), now);
            }

            // Sleep until next cycle, but wake early if refresh is requested.
            if refresh_flag.load(Ordering::Acquire) {
                continue;
            }
            let deadline = Instant::now()
                + Duration::from_secs(refresh_override.unwrap_or(config.refresh_sec).max(1));
            loop {
                if shutdown.load(Ordering::SeqCst) {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
                if refresh_flag.load(Ordering::Relaxed) {
                    break;
                }
                if Instant::now() >= deadline {
                    break;
                }
                if std::fs::metadata(&config_path)
                    .and_then(|m| m.modified())
                    .ok()
                    != config_modified
                {
                    break;
                }
            }
        }
    })
}

/// Month-to-date (UTC) spend for each valid budget, reading each needed local
/// log source once.
fn budget_spend(
    budgets: &[usagestat_core::budgets::BudgetConfig],
    now: chrono::DateTime<Utc>,
) -> Vec<(usagestat_core::budgets::BudgetConfig, f64)> {
    use chrono::{Datelike, TimeZone};
    let month_start = Utc
        .with_ymd_and_hms(now.year(), now.month(), 1, 0, 0, 0)
        .single()
        .unwrap_or(now);
    let valid: Vec<_> = budgets
        .iter()
        .enumerate()
        .filter(|(index, budget)| match budget.validate() {
            Ok(()) => true,
            Err(error) => {
                log::warn!("budget {index} is skipped: {error}");
                false
            }
        })
        .map(|(_, budget)| budget)
        .collect();
    let mut spent = vec![0.0; valid.len()];
    for source in usagestat_core::budgets::SOURCES {
        if !valid.iter().any(|b| b.counts(source)) {
            continue;
        }
        let result = local_usage_cache::with_events(source, |events| {
            for (total, budget) in spent.iter_mut().zip(&valid) {
                if budget.counts(source) {
                    *total +=
                        local_usage::spend_since(events, month_start, budget.project.as_deref());
                }
            }
        });
        if let Err(error) = result {
            log::debug!("budget spend for {source} unavailable: {error}");
        }
    }
    valid.into_iter().cloned().zip(spent).collect()
}

fn serve(
    listener: TcpListener,
    state: Arc<Mutex<AppState>>,
    refresh_flag: Arc<AtomicBool>,
    management: Arc<cliproxy::ManagementApi>,
    run_usage: Option<Arc<run_usage::RunUsageApi>>,
    shutdown: Arc<AtomicBool>,
) -> Result<()> {
    listener.set_nonblocking(true)?;
    log::info!("listening on http://{}", listener.local_addr()?);
    let connections = Arc::new(AtomicUsize::new(0));
    let hub = state.lock().expect("app state poisoned").hub.clone();

    while !shutdown.load(Ordering::SeqCst) {
        let state = Arc::clone(&state);
        let flag = Arc::clone(&refresh_flag);
        let management = Arc::clone(&management);
        let run_usage = run_usage.clone();
        match listener.accept() {
            Ok((mut stream, _)) => {
                let remote = run_usage.is_some() || hub.as_ref().is_some_and(|hub| hub.enabled());
                let lease = if remote {
                    if connections
                        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                            (value < 128).then_some(value + 1)
                        })
                        .is_err()
                    {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                        let _ = stream
                            .write_all(run_usage::error(503, "CONNECTION_CAPACITY").as_bytes());
                        continue;
                    }
                    Some(ConnectionLease(Arc::clone(&connections)))
                } else {
                    None
                };
                thread::spawn(move || {
                    let _lease = lease;
                    handle_connection(stream, state, flag, management, run_usage)
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20))
            }
            Err(e) => return Err(e).context("accept daemon connection"),
        }
    }

    Ok(())
}

struct ConnectionLease(Arc<AtomicUsize>);
impl Drop for ConnectionLease {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn handle_connection(
    mut stream: TcpStream,
    state: Arc<Mutex<AppState>>,
    refresh_flag: Arc<AtomicBool>,
    management: Arc<cliproxy::ManagementApi>,
    run_usage: Option<Arc<run_usage::RunUsageApi>>,
) {
    // Winsock accept inherits the listener's nonblocking mode. A request can
    // arrive in several packets; keep this bounded handler blocking so partial
    // headers are read completely instead of treating WouldBlock as bad HTTP.
    if stream.set_nonblocking(false).is_err() {
        return;
    }
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut shutdown_after_response = None;
    let from = stream.peer_addr().ok().map(|address| address.ip());
    let hub = state.lock().expect("app state poisoned").hub.clone();
    let body = |request: &http_request::Request| match &hub {
        Some(hub) if hub::HubApi::handles(&request.path) => hub.body(request),
        _ => http_request::Body::Keep(http_request::MAX_BODY_BYTES),
    };
    let response = match http_request::read_request_with(&mut stream, body) {
        Ok(request) if run_usage::RunUsageApi::handles(&request.path) => {
            run_usage.as_ref().map_or_else(
                || run_usage::error(404, "INGESTION_DISABLED"),
                |api| api.route(&request),
            )
        }
        Ok(request) if hub::HubApi::handles(&request.path) => hub.as_ref().map_or_else(
            || hub::error(404, "hub_disabled"),
            |hub| hub.route(&request, &state, hub::Via::Main, from),
        ),
        Ok(request) if settings::SettingsApi::handles(&request.path) => {
            let api = state.lock().expect("app state poisoned").settings.clone();
            api.map_or_else(
                || {
                    response_text(
                        404,
                        "Not Found",
                        "application/json",
                        r#"{"error":"dashboard_settings_disabled"}"#,
                    )
                },
                |api| api.route(&request, &state, &refresh_flag),
            )
        }
        Ok(request) => {
            let controlled = state
                .lock()
                .expect("app state poisoned")
                .control
                .route(&request);
            controlled
                .map(|reply| {
                    shutdown_after_response = reply.shutdown;
                    reply.response
                })
                .or_else(|| management.route(&request, &state))
                .unwrap_or_else(|| {
                    route(
                        &request.method,
                        &request.path,
                        &request.query,
                        &state,
                        &refresh_flag,
                    )
                })
        }
        Err(rejected) if rejected.path.as_deref().is_some_and(hub::HubApi::handles) => {
            hub::unreadable(rejected.path.as_deref())
        }
        Err(_) => response_json(400, "Bad Request", r#"{"error":"invalid_request"}"#),
    };
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Write);
    if let Some(shutdown) = shutdown_after_response {
        shutdown.store(true, Ordering::SeqCst);
    }
    http_request::linger(&stream);
}

fn route(
    method: &str,
    path: &str,
    query: &str,
    state: &Arc<Mutex<AppState>>,
    refresh_flag: &Arc<AtomicBool>,
) -> String {
    if method == "OPTIONS" {
        return response_no_content();
    }

    // POST /v1/refresh — trigger immediate re-probe
    if method == "POST" && path == "/v1/refresh" {
        refresh_flag.store(true, Ordering::Relaxed);
        return response_json(200, "OK", r#"{"status":"refresh_scheduled"}"#);
    }

    if method != "GET" {
        return response_json(
            405,
            "Method Not Allowed",
            r#"{"error":"method_not_allowed"}"#,
        );
    }

    if path == "/health" {
        let mut body = state
            .lock()
            .expect("app state poisoned")
            .identity
            .clone()
            .unwrap_or_else(|| json!({}));
        body["status"] = json!("ok");
        return response_json(200, "OK", &body.to_string());
    }

    if path == "/v1/capabilities" {
        let providers = state.lock().expect("app state poisoned").providers.clone();
        let body = serde_json::to_string(&usagestat_core::capabilities::current(&providers))
            .expect("serialize capabilities");
        return response_json(200, "OK", &body);
    }

    if path == "/dashboard" || path == "/" {
        return response_html(200, "OK", DASHBOARD_HTML);
    }

    if path == "/dashboard/trends.js" {
        return response_text(
            200,
            "OK",
            "text/javascript; charset=utf-8",
            DASHBOARD_TRENDS_JS,
        );
    }

    if path == "/dashboard/settings.js" {
        return response_text(
            200,
            "OK",
            "text/javascript; charset=utf-8",
            DASHBOARD_SETTINGS_JS,
        );
    }
    if path == "/dashboard/projects.js" {
        return response_text(
            200,
            "OK",
            "text/javascript; charset=utf-8",
            DASHBOARD_PROJECTS_JS,
        );
    }
    if path == "/dashboard/backend.js" {
        return response_text(
            200,
            "OK",
            "text/javascript; charset=utf-8",
            DASHBOARD_BACKEND_JS,
        );
    }

    if path == "/v1/providers" {
        let providers = state.lock().expect("app state poisoned").providers.clone();
        let body = serde_json::to_string(&providers).unwrap_or_else(|_| "[]".into());
        return response_json(200, "OK", &body);
    }

    if path == "/v1/icon-catalog" {
        let providers = state.lock().expect("app state poisoned").providers.clone();
        return response_json(200, "OK", &icon_catalog::public_catalog(&providers).to_string());
    }

    if let Some(id) = path.strip_prefix("/v1/icons/") {
        let providers = state.lock().expect("app state poisoned").providers.clone();
        if let Some(reply) = icon_catalog::serve(id, query, &providers) {
            return reply;
        }
        // Resolve only registered assets, never an arbitrary request-supplied path.
        let icon = providers
            .iter()
            .find(|provider| provider.id == id)
            .and_then(|provider| provider.icon.as_ref());
        if let Some(icon) = icon {
            let file = icon.color_path.as_ref().or(icon.path.as_ref());
            if let Some(file) = file.filter(|file| file.ends_with(".svg")) {
                if std::fs::metadata(file)
                    .map(|meta| meta.len() <= 128 * 1024)
                    .unwrap_or(false)
                {
                    if let Ok(svg) = std::fs::read_to_string(file) {
                        return icon_catalog::response_svg(&svg);
                    }
                }
            }
        }
        return response_json(404, "Not Found", r#"{"error":"icon_not_found"}"#);
    }

    if path == "/v1/usage" {
        let guard = state.lock().expect("app state poisoned");
        let snapshots = ordered_snapshots(&guard);
        let body = serde_json::to_string(&snapshots).unwrap_or_else(|_| "[]".into());
        return response_json(200, "OK", &body);
    }

    if path == "/v1/machines" {
        let config = state.lock().expect("app state poisoned").sync.clone();
        return response_json(200, "OK", &sync::serve(config.as_ref()).to_string());
    }

    if path == "/v1/status" {
        let guard = state.lock().expect("app state poisoned");
        let body = serde_json::to_string(&guard.status.report(&guard.providers))
            .unwrap_or_else(|_| "[]".into());
        return response_json(200, "OK", &body);
    }

    if path == "/metrics" {
        let guard = state.lock().expect("app state poisoned");
        let snapshots = ordered_snapshots(&guard);
        let enabled: Vec<_> = snapshots
            .iter()
            .filter(|snapshot| {
                guard
                    .providers
                    .iter()
                    .any(|provider| provider.enabled && provider.id == snapshot.provider_id)
            })
            .collect();
        return response_text(
            200,
            "OK",
            "text/plain; version=0.0.4; charset=utf-8",
            &prometheus::render(&enabled),
        );
    }

    if path == "/v1/history" || path == "/v1/history/quota" {
        return history::serve(None, query);
    }
    if let Some(provider_id) = path.strip_prefix("/v1/history/quota/") {
        return history::serve(Some(provider_id), query);
    }

    if path == "/v1/history/daily" {
        if query.split('&').any(|pair| pair == "includeSources=true") {
            return serve_saved_daily_sources(None);
        }
        return serve_all_saved_daily_history();
    }

    if let Some(provider_id) = path.strip_prefix("/v1/history/models/") {
        return match usage_daily::selected_model_daily_rows(provider_id) {
            Ok(rows) => response_json(
                200,
                "OK",
                &json!({"daily":rows,"timeZone":"UTC"}).to_string(),
            ),
            Err(_) => response_json(
                500,
                "Internal Server Error",
                r#"{"error":"history_unavailable"}"#,
            ),
        };
    }

    if let Some(provider_id) = path.strip_prefix("/v1/history/daily/") {
        if query.split('&').any(|pair| pair == "includeSources=true") {
            return serve_saved_daily_sources(Some(provider_id));
        }
        if let Some((id, period)) = provider_id.split_once('/') {
            match usage_daily::selected_daily_rows(id) {
                Ok(mut rows) => {
                    if let Err(error) =
                        usage_daily::filter_period(&mut rows, period, Utc::now().date_naive())
                    {
                        return response_json(
                            400,
                            "Bad Request",
                            &json!({"error": error}).to_string(),
                        );
                    }
                    return response_json(
                        200,
                        "OK",
                        &json!({"daily":rows,"period":period,"timeZone":"UTC"}).to_string(),
                    );
                }
                Err(_) => {
                    return response_json(
                        500,
                        "Internal Server Error",
                        r#"{"error":"history_unavailable"}"#,
                    );
                }
            }
        }
        return serve_saved_usage_report(provider_id, "daily");
    }

    if path == "/v1/pricing" {
        return response_json(200, "OK", &pricing::status_json());
    }

    if let Some(provider_id) = path.strip_prefix("/v1/cost/") {
        return serve_cost(provider_id);
    }

    if let Some(rest) = path
        .strip_prefix("/v1/local-usage/")
        .or_else(|| path.strip_prefix("/v1/ccusage/"))
    {
        return serve_local_usage_report(rest, query);
    }

    if let Some(provider_id) = path.strip_prefix("/v1/history/") {
        return history::serve(Some(provider_id), query);
    }

    if let Some(provider_id) = path.strip_prefix("/v1/usage/") {
        let guard = state.lock().expect("app state poisoned");
        return match guard.cache.get(provider_id) {
            Some(snap) => {
                let body = serde_json::to_string(snap).unwrap_or_else(|_| "{}".into());
                response_json(200, "OK", &body)
            }
            None => response_json(404, "Not Found", r#"{"error":"provider_not_found"}"#),
        };
    }

    response_json(404, "Not Found", r#"{"error":"not_found"}"#)
}

fn response_json(status: u16, reason: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Connection: close\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type, Authorization, X-Management-Key\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

fn serve_cost(provider_id: &str) -> String {
    if let Some(response) = saved_cost_response(provider_id) {
        return response;
    }

    let Some(canonical) = local_usage::LocalSource::from_alias(provider_id).map(|s| s.id()) else {
        return serve_saved_cost(provider_id);
    };
    match local_usage_cache::report(canonical, "daily") {
        Ok(_) => saved_cost_response(canonical).unwrap_or_else(|| response_json(200, "OK",
            &json!({"provider":canonical,"currency":"USD","daily":[],"totals":ModelAggregate::default()}).to_string())),
        Err(error) if error.is::<usagestat_core::provider_paths::ProviderPathError>() => {
            provider_path_error_response()
        }
        Err(_) => serve_saved_cost(provider_id),
    }
}

fn serve_local_usage_report(rest: &str, query: &str) -> String {
    let mut parts = rest.split('/');
    let provider_id = parts.next().unwrap_or_default();
    let report = parts.next().unwrap_or("daily");
    if parts.next().is_some() {
        return response_json(404, "Not Found", r#"{"error":"not_found"}"#);
    }
    if report == "whatif" {
        return serve_what_if(provider_id, query);
    }
    if report == "recent" {
        return serve_recent_local_days(provider_id, query);
    }
    // session and blocks take limit=1-1000; session also order=recent.
    let (mut limit, mut recent) = (None, false);
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        match pair.split_once('=') {
            Some(("limit", v)) if matches!(report, "session" | "blocks") => {
                limit = v
                    .parse::<usize>()
                    .ok()
                    .filter(|limit| (1..=1000).contains(limit));
                if limit.is_none() {
                    recent = false;
                    break;
                }
            }
            Some(("order", "recent")) if report == "session" => recent = true,
            _ => {
                limit = None;
                recent = false;
                break;
            }
        }
    }
    if !query.is_empty() && limit.is_none() && !recent {
        return response_json(
            400,
            "Bad Request",
            r#"{"error":"limit must be 1-1000 for session or blocks reports; session also takes order=recent"}"#,
        );
    }
    let Some(source) = local_usage::LocalSource::from_alias(provider_id) else {
        return serve_saved_usage_report(provider_id, report);
    };
    let provider = source.id();
    // An explicitly selected missing profile must not return a saved reading
    // from an earlier account. This only validates roots; it does not scan logs.
    if source.roots().is_err() {
        return provider_path_error_response();
    }
    if matches!(report, "daily" | "weekly" | "monthly") {
        if let Some(response) = saved_usage_report_response(provider_id, report) {
            return response;
        }
    }
    if !matches!(
        report,
        "daily"
            | "weekly"
            | "monthly"
            | "session"
            | "blocks"
            | "models"
            | "hourly"
            | "projects"
            | "branches"
            | "project-hours"
    ) {
        return response_json(
            400,
            "Bad Request",
            r#"{"error":{"code":"BAD_REPORT","message":"Unsupported usage report"}}"#,
        );
    }

    let report = if recent { "session-recent" } else { report };
    match local_usage_cache::report_limited(provider, report, limit) {
        Ok(body) => response_json(200, "OK", &body),
        Err(e) => {
            if e.is::<usagestat_core::provider_paths::ProviderPathError>() {
                return provider_path_error_response();
            }
            log::warn!("local usage report failed: {e}");
            serve_saved_usage_report(provider_id, report)
        }
    }
}

/// `/v1/local-usage/<provider>/recent?opts=<json>`: what the host gives plugins
/// as `ctx.host.localUsage.daily(opts)`, for the CLI's own plugin runs. Reads
/// the published summary only; never scans logs.
fn serve_recent_local_days(provider_id: &str, query: &str) -> String {
    let opts = reqwest::Url::parse(&format!("http://localhost/?{query}"))
        .ok()
        .and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "opts")
                .map(|(_, value)| value.into_owned())
        })
        .unwrap_or_default();
    response_json(200, "OK", &local_usage_cache::plugin_daily(provider_id, &opts))
}

/// `/v1/local-usage/<provider>/whatif?model=<id>[&days=N][&from=<id>]`: recost
/// local usage as if it ran on another model.
fn serve_what_if(provider_id: &str, query: &str) -> String {
    let bad = |message: &str| {
        response_json(
            400,
            "Bad Request",
            &json!({"error":{"code":"BAD_WHATIF","message":message}}).to_string(),
        )
    };
    fn model_id(v: &str) -> Option<&str> {
        (!v.is_empty() && v.len() <= 128).then_some(v).filter(|v| {
            v.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-:".contains(c))
        })
    }
    let (mut model, mut days, mut from) = (None, None, None);
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        match pair.split_once('=') {
            Some(("model", v)) => model = model_id(v),
            Some(("from", v)) => from = model_id(v),
            Some(("days", v)) => days = v.parse::<i64>().ok().filter(|d| (1..=3650).contains(d)),
            _ => return bad("Unknown parameter; use model, days and from"),
        }
    }
    let Some(model) = model else {
        return bad("model is required, for example model=claude-sonnet-5-5");
    };
    let Some(source) = local_usage::LocalSource::from_alias(provider_id) else {
        return bad("What-if needs a local log source: claude, codex, gemini or amp");
    };
    let since = days.map(|d| Utc::now() - chrono::Duration::days(d));
    match local_usage_cache::with_events(source.id(), |events| {
        local_usage::what_if(events, model, since, from)
    }) {
        Ok(Ok(body)) => response_json(200, "OK", &body.to_string()),
        Ok(Err(error)) => bad(&error.to_string()),
        Err(error) if error.is::<usagestat_core::provider_paths::ProviderPathError>() => {
            provider_path_error_response()
        }
        Err(error) => {
            log::warn!("what-if report failed: {error}");
            response_json(
                500,
                "Internal Server Error",
                r#"{"error":"whatif_unavailable"}"#,
            )
        }
    }
}

fn provider_path_error_response() -> String {
    response_json(
        200,
        "OK",
        r#"{"error":{"code":"LOCAL_USAGE_PATH_UNAVAILABLE","message":"Provider profile directory unavailable; check CLAUDE_CONFIG_DIR, CODEX_HOME, GEMINI_DATA_DIR or AMP_DATA_DIR"}}"#,
    )
}

fn serve_saved_usage_report(provider_id: &str, report: &str) -> String {
    saved_usage_report_response(provider_id, report).unwrap_or_else(|| {
        response_json(
            200,
            "OK",
            r#"{"error":{"code":"UNAVAILABLE","message":"Saved daily usage is not available for this provider"}}"#,
        )
    })
}

fn serve_saved_daily_sources(provider_path: Option<&str>) -> String {
    let (provider_id, period) = match provider_path.and_then(|path| path.split_once('/')) {
        Some((id, period)) => (Some(id), Some(period)),
        None => (provider_path, None),
    };
    let rows = match usage_daily::selected_daily_rows_with_sources(provider_id) {
        Ok(rows) => rows,
        Err(_) => {
            return response_json(
                500,
                "Internal Server Error",
                r#"{"error":"history_unavailable"}"#,
            );
        }
    };
    let mut body = json!({"daily":rows});
    if let Some(period) = period {
        let today = Utc::now().date_naive();
        let start = match usage_daily::period_start(period, today) {
            Ok(start) => start,
            Err(error) => {
                return response_json(400, "Bad Request", &json!({"error":error}).to_string());
            }
        };
        body["daily"].as_array_mut().unwrap().retain(|row| {
            row["date"]
                .as_str()
                .and_then(|date| chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok())
                .is_some_and(|day| day <= today && start.is_none_or(|start| day >= start))
        });
        body["period"] = json!(period);
        body["timeZone"] = json!("UTC");
    } else if provider_id.is_some() && body["daily"].as_array().is_some_and(Vec::is_empty) {
        return response_json(
            200,
            "OK",
            r#"{"error":{"code":"UNAVAILABLE","message":"Saved daily usage is not available for this provider"}}"#,
        );
    }
    response_json(200, "OK", &body.to_string())
}

fn serve_all_saved_daily_history() -> String {
    match usage_daily::all_selected_daily_rows() {
        Ok(rows) => {
            let body =
                serde_json::to_string(&json!({ "daily": rows })).unwrap_or_else(|_| "{}".into());
            response_json(200, "OK", &body)
        }
        Err(e) => {
            log::warn!("saved daily history failed: {e}");
            response_json(
                200,
                "OK",
                r#"{"error":{"code":"UNAVAILABLE","message":"Saved daily usage history unavailable"}}"#,
            )
        }
    }
}

fn saved_usage_report_response(provider_id: &str, report: &str) -> Option<String> {
    match usage_daily::report_json(provider_id, report) {
        Ok(value) => {
            if value.get("error").is_some() {
                return None;
            }
            let body = serde_json::to_string(&value).unwrap_or_else(|_| "{}".into());
            Some(response_json(200, "OK", &body))
        }
        Err(e) => {
            log::warn!("saved daily usage report failed: {e}");
            None
        }
    }
}

fn serve_saved_cost(provider_id: &str) -> String {
    saved_cost_response(provider_id).unwrap_or_else(|| {
        response_json(
            200,
            "OK",
            r#"{"error":{"code":"UNSUPPORTED","message":"Cost data not available for this provider"}}"#,
        )
    })
}

fn saved_cost_response(provider_id: &str) -> Option<String> {
    match usage_daily::selected_daily_rows(provider_id) {
        Ok(rows) if !rows.is_empty() => {
            let totals = rows.iter().fold(ModelAggregate::default(), |mut acc, row| {
                acc.add(&row.metrics());
                acc
            });
            let body = serde_json::to_string(&json!({
                "provider": provider_id,
                "currency": "USD",
                "daily": rows,
                "totals": totals,
                "costKnown": rows.iter().all(|row| row.cost_known),
                "tokensKnown": rows.iter().all(|row| row.tokens_known),
            }))
            .unwrap_or_else(|_| "{}".into());
            Some(response_json(200, "OK", &body))
        }
        Ok(_) => None,
        Err(e) => {
            log::warn!("saved daily cost report failed: {e}");
            None
        }
    }
}

fn response_html(status: u16, reason: &str, body: &str) -> String {
    response_text(status, reason, "text/html; charset=utf-8", body)
}

fn response_text(status: u16, reason: &str, content_type: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Connection: close\r\n\
         Content-Type: {content_type}\r\n\
         Cache-Control: no-store\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

fn response_no_content() -> String {
    "HTTP/1.1 204 No Content\r\n\
     Connection: close\r\n\
     Access-Control-Allow-Origin: *\r\n\
     Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
     Access-Control-Allow-Headers: Content-Type, Authorization, X-Management-Key\r\n\r\n"
        .to_string()
}

fn ordered_snapshots(state: &AppState) -> Vec<UsageSnapshot> {
    let mut snapshots = Vec::new();
    for provider in &state.providers {
        if !provider.enabled {
            continue;
        }
        if let Some(snapshot) = state.cache.get(&provider.id) {
            snapshots.push(snapshot.clone());
        }
    }
    let seen: std::collections::HashSet<String> = snapshots
        .iter()
        .map(|snapshot| snapshot.provider_id.clone())
        .collect();
    for snapshot in state.cache.list() {
        if !seen.contains(&snapshot.provider_id) {
            snapshots.push(snapshot);
        }
    }
    snapshots
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotRecord {
    ts: String,
    #[serde(alias = "provider_id")]
    provider_id: String,
    #[serde(alias = "display_name")]
    display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    plan: Option<String>,
    #[serde(alias = "primary_percent")]
    primary_percent: f64,
    #[serde(alias = "input_tokens")]
    input_tokens: Option<u64>,
    #[serde(alias = "output_tokens")]
    output_tokens: Option<u64>,
    #[serde(default, alias = "cache_read_tokens")]
    cache_read_tokens: Option<u64>,
    #[serde(default, alias = "cache_creation_tokens")]
    cache_creation_tokens: Option<u64>,
    #[serde(default, alias = "total_tokens")]
    total_tokens: Option<u64>,
    cost: Option<f64>,
    #[serde(alias = "reset_time")]
    reset_time: Option<String>,
    #[serde(default)]
    progress: Vec<HistoryProgressRecord>,
    #[serde(default)]
    text: Vec<HistoryTextRecord>,
    #[serde(default)]
    badges: Vec<HistoryBadgeRecord>,
    #[serde(default)]
    charts: Vec<HistoryBarChartRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryProgressRecord {
    label: String,
    used: f64,
    limit: f64,
    percent: Option<f64>,
    format: String,
    suffix: Option<String>,
    resets_at: Option<String>,
    period_duration_ms: Option<u64>,
    detail: Option<String>,
    color: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryTextRecord {
    label: String,
    value: String,
    color: Option<String>,
    subtitle: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryBadgeRecord {
    label: String,
    text: String,
    color: Option<String>,
    subtitle: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryBarChartRecord {
    label: String,
    points: Vec<HistoryBarChartPoint>,
    note: Option<String>,
    color: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryBarChartPoint {
    label: String,
    value: f64,
    value_label: Option<String>,
}

fn history_record_from_snapshot(snapshot: &UsageSnapshot) -> SnapshotRecord {
    let metrics = NormalizedMetrics::from_snapshot(snapshot);
    let progress = progress_history(snapshot);
    let text = text_history(snapshot);
    let badges = badge_history(snapshot);
    let charts = bar_chart_history(snapshot);
    let token_breakdown = token_breakdown(snapshot, &metrics);
    SnapshotRecord {
        ts: snapshot.fetched_at.to_rfc3339(),
        provider_id: snapshot.provider_id.clone(),
        display_name: snapshot.display_name.clone(),
        source: snapshot.source.clone(),
        state: snapshot.state.map(|state| {
            serde_json::to_value(state)
                .expect("provider state")
                .as_str()
                .expect("state name")
                .to_owned()
        }),
        plan: snapshot.plan.clone(),
        primary_percent: metrics.primary_percent,
        input_tokens: token_breakdown.input.or(metrics.input_tokens),
        output_tokens: token_breakdown.output.or(metrics.output_tokens),
        cache_read_tokens: token_breakdown.cache_read,
        cache_creation_tokens: token_breakdown.cache_creation,
        total_tokens: token_breakdown.total.or_else(|| {
            Some(
                [
                    token_breakdown.input.or(metrics.input_tokens),
                    token_breakdown.output.or(metrics.output_tokens),
                    token_breakdown.cache_read,
                    token_breakdown.cache_creation,
                ]
                .into_iter()
                .flatten()
                .sum(),
            )
            .filter(|total| *total > 0)
        }),
        cost: metrics.cost,
        reset_time: metrics.reset_time,
        progress,
        text,
        badges,
        charts,
    }
}

fn progress_history(snapshot: &UsageSnapshot) -> Vec<HistoryProgressRecord> {
    snapshot
        .metrics
        .iter()
        .filter_map(|metric| match metric {
            MetricLine::Progress {
                label,
                used,
                limit,
                format,
                resets_at,
                period_duration_ms,
                detail,
                color,
            } => {
                let (format_name, suffix) = match format {
                    ProgressFormat::Percent => ("percent".to_string(), None),
                    ProgressFormat::Dollars => ("dollars".to_string(), None),
                    ProgressFormat::Count { suffix } => ("count".to_string(), Some(suffix.clone())),
                };
                Some(HistoryProgressRecord {
                    label: label.clone(),
                    used: *used,
                    limit: *limit,
                    percent: (*limit > 0.0).then(|| (*used / *limit * 100.0).clamp(0.0, 100.0)),
                    format: format_name,
                    suffix,
                    resets_at: resets_at.map(|dt| dt.to_rfc3339()),
                    period_duration_ms: *period_duration_ms,
                    detail: detail.clone(),
                    color: color.clone(),
                })
            }
            _ => None,
        })
        .collect()
}

fn text_history(snapshot: &UsageSnapshot) -> Vec<HistoryTextRecord> {
    snapshot
        .metrics
        .iter()
        .filter_map(|metric| match metric {
            MetricLine::Text {
                label,
                value,
                color,
                subtitle,
            } => Some(HistoryTextRecord {
                label: label.clone(),
                value: value.clone(),
                color: color.clone(),
                subtitle: subtitle.clone(),
            }),
            _ => None,
        })
        .collect()
}

fn badge_history(snapshot: &UsageSnapshot) -> Vec<HistoryBadgeRecord> {
    snapshot
        .metrics
        .iter()
        .filter_map(|metric| match metric {
            MetricLine::Badge {
                label,
                text,
                color,
                subtitle,
            } => Some(HistoryBadgeRecord {
                label: label.clone(),
                text: text.clone(),
                color: color.clone(),
                subtitle: subtitle.clone(),
            }),
            _ => None,
        })
        .collect()
}

fn bar_chart_history(snapshot: &UsageSnapshot) -> Vec<HistoryBarChartRecord> {
    snapshot
        .metrics
        .iter()
        .filter_map(|metric| match metric {
            MetricLine::BarChart {
                label,
                points,
                note,
                color,
            } => Some(HistoryBarChartRecord {
                label: label.clone(),
                points: points
                    .iter()
                    .map(|point| HistoryBarChartPoint {
                        label: point.label.clone(),
                        value: point.value,
                        value_label: point.value_label.clone(),
                    })
                    .collect(),
                note: note.clone(),
                color: color.clone(),
            }),
            _ => None,
        })
        .collect()
}

#[derive(Default)]
struct TokenBreakdown {
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    cache_creation: Option<u64>,
    total: Option<u64>,
}

fn token_breakdown(snapshot: &UsageSnapshot, metrics: &NormalizedMetrics) -> TokenBreakdown {
    let mut out = TokenBreakdown {
        input: metrics.input_tokens,
        output: metrics.output_tokens,
        ..TokenBreakdown::default()
    };

    for metric in &snapshot.metrics {
        match metric {
            MetricLine::Progress {
                label,
                used,
                format,
                ..
            } => {
                if matches!(format, ProgressFormat::Count { .. }) {
                    assign_token_value(&mut out, label, *used);
                }
            }
            MetricLine::Text { label, value, .. } => {
                if let Some(value) = parse_u64_loose(value) {
                    assign_token_u64(&mut out, label, value);
                }
            }
            MetricLine::Badge { label, text, .. } => {
                if let Some(value) = parse_u64_loose(text) {
                    assign_token_u64(&mut out, label, value);
                }
            }
            MetricLine::BarChart { .. } => {}
        }
    }

    let total = [out.input, out.output, out.cache_read, out.cache_creation]
        .into_iter()
        .flatten()
        .sum::<u64>();
    if total > 0 {
        out.total = Some(total);
    }
    out
}

fn assign_token_value(out: &mut TokenBreakdown, label: &str, value: f64) {
    if value.is_finite() && value >= 0.0 {
        assign_token_u64(out, label, value.min(u64::MAX as f64) as u64);
    }
}

fn assign_token_u64(out: &mut TokenBreakdown, label: &str, value: u64) {
    let label = label.to_lowercase();
    if !(label.contains("token") || label.contains("tok")) {
        return;
    }
    if label.contains("cache") && (label.contains("read") || label.contains("hit")) {
        out.cache_read = Some(value);
    } else if label.contains("cache")
        && (label.contains("write") || label.contains("creation") || label.contains("create"))
    {
        out.cache_creation = Some(value);
    } else if label.contains("output") || label.contains("completion") {
        out.output = Some(value);
    } else if label.contains("input") || label.contains("prompt") {
        out.input = Some(value);
    } else if label.contains("total") {
        out.total = Some(value);
    }
}

fn parse_u64_loose(value: &str) -> Option<u64> {
    let digits: String = value.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

fn append_history_record(path: &std::path::Path, record: &SnapshotRecord) -> Result<()> {
    let mut line = serde_json::to_vec(record).context("serialize history record")?;
    line.push(10);
    usagestat_core::storage::append_private(path, &line)
        .with_context(|| format!("append history {}", path.display()))
}

fn collection_targets<'a>(
    providers: &'a [LoadedProvider],
    config: &'a AppConfig,
) -> Vec<(
    &'a LoadedProvider,
    Option<&'a usagestat_core::config::ProviderConfig>,
)> {
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for configured in &config.providers {
        if let Some(provider) = providers.iter().find(|p| p.manifest.id == configured.id) {
            let key = configured.instance_id.as_deref().unwrap_or(&configured.id);
            if seen.insert(key.to_string()) {
                result.push((provider, Some(configured)));
            }
        }
    }
    for provider in providers {
        if !config
            .providers
            .iter()
            .any(|p| p.id == provider.manifest.id)
            && seen.insert(provider.manifest.id.clone())
        {
            result.push((provider, None));
        }
    }
    result
}

fn provider_summaries(providers: &[LoadedProvider], config: &AppConfig) -> Vec<ProviderSummary> {
    collection_targets(providers, config)
        .into_iter()
        .map(|(p, configured)| ProviderSummary {
            id: configured
                .and_then(|c| c.instance_id.clone())
                .unwrap_or_else(|| p.manifest.id.clone()),
            plugin_id: configured
                .and_then(|c| c.instance_id.as_ref())
                .map(|_| p.manifest.id.clone()),
            tab_parent: configured.and_then(|c| c.tab_parent.clone()),
            name: configured
                .and_then(|c| c.display_name.clone())
                .unwrap_or_else(|| p.manifest.name.clone()),
            enabled: configured.map_or(p.manifest.enabled_by_default, |c| c.enabled),
            supported_modes: p.manifest.supported_modes.clone(),
            auto_mode: p.manifest.auto_mode.clone(),
            web_url: p.manifest.web_url.clone(),
            status_page_url: p.manifest.resolved_status_page_url(),
            usage_dashboard_url: p.manifest.resolved_usage_dashboard_url(),
            icon: p.manifest.resolved_icon(&p.dir),
        })
        .collect()
}

fn sort_providers(providers: &mut [LoadedProvider], config: &AppConfig) {
    let order: HashMap<&str, usize> = config
        .providers
        .iter()
        .enumerate()
        .map(|(index, provider)| (provider.id.as_str(), index))
        .collect();
    providers.sort_by(|a, b| {
        let ao = order.get(a.manifest.id.as_str()).copied();
        let bo = order.get(b.manifest.id.as_str()).copied();
        match (ao, bo) {
            (Some(a_index), Some(b_index)) => a_index.cmp(&b_index),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.manifest.id.cmp(&b.manifest.id),
        }
    });
}
