use crate::host_api;
use chrono::{DateTime, Utc};
use rquickjs::{
    Array, Context, Ctx, Object, Runtime, Value, context::EvalOptions, promise::MaybePromise,
};
use std::sync::{Arc, Mutex};
use usagestat_core::{
    BarChartPoint, LoadedProvider, MetricLine, ProbeTrigger, ProgressFormat, ProviderConfig,
    ProviderManifest, UsageSnapshot, hub, paths,
};

/// Probe as a scheduled collection. See [`probe_provider_with_trigger`].
pub fn probe_provider(
    provider: &LoadedProvider,
    source_mode: &str,
    provider_config: Option<&ProviderConfig>,
) -> UsageSnapshot {
    probe_provider_with_trigger(
        provider,
        source_mode,
        provider_config,
        ProbeTrigger::Scheduled,
    )
}

/// `trigger` lets providers that throttle a vendor CLI honor a refresh the
/// user asked for.
pub fn probe_provider_with_trigger(
    provider: &LoadedProvider,
    source_mode: &str,
    provider_config: Option<&ProviderConfig>,
    trigger: ProbeTrigger,
) -> UsageSnapshot {
    probe_provider_recorded(provider, source_mode, provider_config, trigger).0
}

/// Also returns what a remote hub needs to know about the reading: whose limit
/// it is and which lines came from local logs. The record is private; a
/// snapshot alone is safe on the daemon's open routes.
pub fn probe_provider_recorded(
    provider: &LoadedProvider,
    source_mode: &str,
    provider_config: Option<&ProviderConfig>,
    trigger: ProbeTrigger,
) -> (UsageSnapshot, hub::ReadingRecord) {
    let (mut snapshot, record) = if source_mode == "custom" {
        (probe_custom(provider, provider_config), Default::default())
    } else {
        probe_native(provider, source_mode, provider_config, trigger)
    };
    if let Some(config) = provider_config {
        if let Some(id) = &config.instance_id {
            snapshot.provider_id = id.clone();
        }
        if let Some(name) = &config.display_name {
            snapshot.display_name = name.clone();
        }
    }
    (snapshot, record)
}

fn probe_custom(provider: &LoadedProvider, config: Option<&ProviderConfig>) -> UsageSnapshot {
    let failure = || {
        UsageSnapshot::error(
            provider.manifest.id.clone(),
            provider.manifest.name.clone(),
            "Custom usage command failed or did not return valid usage JSON",
        )
    };
    let Some(command) = config
        .and_then(|c| c.custom_command.as_deref())
        .filter(|s| !s.trim().is_empty())
    else {
        return failure();
    };
    let result = (|| -> Result<_, ()> {
        #[cfg(windows)]
        let mut shell = usagestat_core::process::command("cmd.exe").map_err(|_| ())?;
        #[cfg(windows)]
        shell.args(["/D", "/S", "/C", command]);
        #[cfg(not(windows))]
        let mut shell = usagestat_core::process::command("sh").map_err(|_| ())?;
        #[cfg(not(windows))]
        shell.args(["-c", command]);
        let output = usagestat_core::process::run(
            shell,
            std::time::Duration::from_secs(90),
            4 * 1024 * 1024,
        )
        .map_err(|_| ())?;
        if !output.status.success() {
            return Err(());
        }
        let mut body: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|_| ())?;
        if body.is_array() {
            body = body.as_array().and_then(|v| v.first()).cloned().ok_or(())?;
        }
        let metrics = body
            .get("metrics")
            .or_else(|| body.get("lines"))
            .cloned()
            .ok_or(())?;
        let mut snapshot = UsageSnapshot::error(
            provider.manifest.id.clone(),
            provider.manifest.name.clone(),
            "invalid custom data",
        );
        snapshot.metrics = serde_json::from_value(metrics).map_err(|_| ())?;
        if snapshot.metrics.iter().any(|m| matches!(m, MetricLine::Progress { used, limit, .. } if !used.is_finite() || !limit.is_finite() || *used < 0.0 || *limit < 0.0)) { return Err(()); }
        snapshot.state = match body.get("state") {
            Some(value) => Some(serde_json::from_value(value.clone()).map_err(|_| ())?),
            None => Some(if snapshot.metrics.iter().any(|m| matches!(m, MetricLine::Badge {label, ..} if label.eq_ignore_ascii_case("error"))) {
                usagestat_core::model::ProviderState::Failed
            } else if snapshot.metrics.is_empty() { usagestat_core::model::ProviderState::NoData } else { usagestat_core::model::ProviderState::Ready }),
        };
        snapshot.source = Some("custom".into());
        if body.get("source").and_then(serde_json::Value::as_str) == Some("error")
            || snapshot.metrics.iter().any(|m| matches!(m, MetricLine::Badge {label, ..} if label.eq_ignore_ascii_case("error"))) {
            snapshot.state = Some(usagestat_core::model::ProviderState::Failed);
        }
        if let Some(value) = body.get("fetchedAt") {
            snapshot.fetched_at = serde_json::from_value(value.clone()).map_err(|_| ())?;
        }
        snapshot.plan = body.get("plan").and_then(|v| v.as_str()).map(str::to_owned);
        Ok(snapshot)
    })();
    result.unwrap_or_else(|_| failure())
}

fn probe_native(
    provider: &LoadedProvider,
    source_mode: &str,
    provider_config: Option<&ProviderConfig>,
    trigger: ProbeTrigger,
) -> (UsageSnapshot, hub::ReadingRecord) {
    if let Some(error) = provider.manifest.check_mode(source_mode) {
        let snapshot = UsageSnapshot::error(
            provider.manifest.id.clone(),
            provider.manifest.name.clone(),
            format!("unsupported: {error}"),
        );
        return (snapshot, Default::default());
    }

    let fallback = || {
        let snapshot = UsageSnapshot::error(
            provider.manifest.id.clone(),
            provider.manifest.name.clone(),
            "plugin runtime error",
        );
        (snapshot, hub::ReadingRecord::default())
    };

    let Ok(rt) = Runtime::new() else {
        return fallback();
    };
    let cancellation = usagestat_core::process::current_cancellation();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    rt.set_memory_limit(128 * 1024 * 1024);
    rt.set_interrupt_handler(Some(Box::new(move || {
        std::time::Instant::now() >= deadline
            || cancellation
                .as_ref()
                .is_some_and(|value| value.is_cancelled())
    })));
    let Ok(ctx) = Context::full(&rt) else {
        return fallback();
    };

    // A probe that fails after finding its login still reports whose it is.
    let record = Arc::new(Mutex::new(hub::ReadingRecord::default()));
    let snapshot = ctx.with(|ctx| {
        run_in_context(
            ctx,
            provider,
            source_mode,
            provider_config,
            trigger,
            &record,
        )
        .unwrap_or_else(|message| {
            UsageSnapshot::error(
                provider.manifest.id.clone(),
                provider.manifest.name.clone(),
                message,
            )
        })
    });
    let record = std::mem::take(&mut *record.lock().expect("reading record poisoned"));
    (snapshot, record)
}

fn run_in_context(
    ctx: Ctx<'_>,
    provider: &LoadedProvider,
    source_mode: &str,
    provider_config: Option<&ProviderConfig>,
    trigger: ProbeTrigger,
    record: &Arc<Mutex<hub::ReadingRecord>>,
) -> Result<UsageSnapshot, String> {
    inject_context(
        &ctx,
        &provider.manifest,
        source_mode,
        provider_config,
        trigger,
        record,
    )
    .map_err(|_| "host api injection failed".to_string())?;

    ctx.eval::<(), _>(include_str!("bundled_provider.js").as_bytes())
        .map_err(|_| "bundled provider adapter injection failed".to_string())?;

    // A stable source name makes QuickJS exceptions actionable without exposing
    // the user's installation path or dumping plugin source/credentials.
    let mut eval_options = EvalOptions::default();
    eval_options.filename = Some(format!(
        "{}/{}",
        provider.manifest.id, provider.manifest.entry
    ));
    ctx.eval_with_options::<(), _>(provider.entry_script.as_bytes(), eval_options)
        .map_err(|error| plugin_error(&ctx, error, "script evaluation"))?;

    let globals = ctx.globals();
    let plugin_obj: Object = globals
        .get("__usagestat_plugin")
        .or_else(|_| globals.get("__openusage_plugin"))
        .map_err(|_| "missing plugin export".to_string())?;
    let probe_fn: rquickjs::Function = plugin_obj
        .get("probe")
        .map_err(|_| "missing probe()".to_string())?;
    let probe_ctx: Value = globals
        .get("__usagestat_ctx")
        .unwrap_or_else(|_| Value::new_undefined(ctx.clone()));
    let result: Object = probe_fn
        .call::<_, MaybePromise>((probe_ctx,))
        .and_then(|value| value.finish())
        .map_err(|error| plugin_error(&ctx, error, "probe"))?;

    let display_name = result
        .get::<_, String>("displayName")
        .unwrap_or_else(|_| provider.manifest.name.clone());
    let source = result.get::<_, String>("source").ok();
    let plan = result.get::<_, String>("plan").ok();
    let (metrics, lines) = parse_metrics(&result)?;
    record.lock().expect("reading record poisoned").lines = lines;
    let now = Utc::now();
    let fetched_at = result
        .get::<_, String>("fetchedAt")
        .ok()
        .and_then(|value| DateTime::parse_from_rfc3339(&value).ok())
        .map(|value| value.with_timezone(&Utc))
        .filter(|value| value.timestamp() > 0 && *value <= now)
        .unwrap_or(now);
    let state = result
        .get::<_, String>("state")
        .ok()
        .and_then(|state| serde_json::from_value(serde_json::Value::String(state)).ok())
        .unwrap_or(if metrics.is_empty() {
            usagestat_core::model::ProviderState::NoData
        } else {
            usagestat_core::model::ProviderState::Ready
        });

    Ok(UsageSnapshot {
        provider_id: provider.manifest.id.clone(),
        display_name,
        source,
        plan,
        metrics,
        fetched_at,
        status_page_url: None,
        pace: None,
        state: Some(state),
    })
}

fn plugin_error(ctx: &Ctx<'_>, error: rquickjs::Error, phase: &str) -> String {
    if !error.is_exception() {
        return format!("Plugin {phase} failed: {error}");
    }
    extract_error_string(ctx)
}

fn extract_error_string(ctx: &Ctx<'_>) -> String {
    let exc = ctx.catch();
    if exc.is_null() || exc.is_undefined() {
        return "The plugin failed.".to_string();
    }
    if let Some(value) = exc.as_string() {
        let message = value.to_string().unwrap_or_default();
        let trimmed = message.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Some(value) = exc.as_object() {
        let message = value.get::<_, String>("message").unwrap_or_default();
        let trimmed = message.trim();
        if !trimmed.is_empty() {
            if let Ok(code) = value.get::<_, String>("code") {
                if serde_json::from_value::<usagestat_core::model::ProviderState>(
                    serde_json::Value::String(code.clone()),
                )
                .is_ok_and(|state| state != usagestat_core::model::ProviderState::Ready)
                {
                    return format!("{code}: {trimmed}");
                }
            }
            // Host exceptions carry typed provider states in their message.
            // Prepending "Error:" would turn these actionable states into a
            // generic failure when the snapshot classifies the diagnostic.
            if usagestat_core::model::ProviderState::from_message(trimmed)
                != usagestat_core::model::ProviderState::Failed
            {
                return trimmed.to_string();
            }
            let name = value.get::<_, String>("name").unwrap_or_default();
            // Ordinary strings and structured provider errors retain their
            // actionable auth/state messages. Native JS errors also need their
            // type and source location (QuickJS often says only "not a function").
            if !name.is_empty() {
                let stack = value.get::<_, String>("stack").unwrap_or_default();
                let frame = stack
                    .lines()
                    .map(str::trim)
                    .find(|line| line.starts_with("at "));
                return match frame {
                    Some(frame) => format!("{name}: {trimmed} ({frame})"),
                    None => format!("{name}: {trimmed}"),
                };
            }
            return trimmed.to_string();
        }
    }
    let debug = format!("{exc:?}");
    if !debug.trim().is_empty() {
        return debug;
    }
    "The plugin failed.".to_string()
}

fn inject_context(
    ctx: &Ctx<'_>,
    manifest: &ProviderManifest,
    source_mode: &str,
    provider_config: Option<&ProviderConfig>,
    trigger: ProbeTrigger,
    record: &Arc<Mutex<hub::ReadingRecord>>,
) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    let app = Object::new(ctx.clone())?;
    app.set("version", env!("CARGO_PKG_VERSION"))?;
    app.set("platform", std::env::consts::OS)?;
    app.set("architecture", std::env::consts::ARCH)?;
    let app_data_dir = paths::data_dir()
        .map_err(|error| rquickjs::Exception::throw_message(ctx, &error.to_string()))?;
    let data_key = provider_config
        .and_then(|c| c.instance_id.as_deref())
        .map(|id| {
            use sha2::Digest;
            format!("instance-{:x}", sha2::Sha256::digest(id.as_bytes()))
        })
        .unwrap_or_else(|| manifest.id.clone());
    let plugin_data_dir = app_data_dir.join("plugins").join(data_key);
    usagestat_core::storage::private_directory(&plugin_data_dir)
        .map_err(|error| rquickjs::Exception::throw_message(ctx, &error.to_string()))?;
    app.set("appDataDir", app_data_dir.to_string_lossy().to_string())?;
    app.set(
        "pluginDataDir",
        plugin_data_dir.to_string_lossy().to_string(),
    )?;

    let probe_ctx = Object::new(ctx.clone())?;
    probe_ctx.set("nowIso", Utc::now().to_rfc3339())?;
    probe_ctx.set("sourceMode", source_mode)?;
    if let Some(web_url) = &manifest.web_url {
        probe_ctx.set("webUrl", web_url.as_str())?;
    }
    if let Some(provider_config) = provider_config {
        let provider_obj = Object::new(ctx.clone())?;
        provider_obj.set("id", provider_config.id.as_str())?;
        if let Some(instance_id) = &provider_config.instance_id {
            provider_obj.set("instanceId", instance_id.as_str())?;
        }
        if let Some(display_name) = &provider_config.display_name {
            provider_obj.set("displayName", display_name.as_str())?;
        }
        if let Some(api_key) = &provider_config.api_key {
            provider_obj.set("apiKey", api_key.as_str())?;
        }
        if let Some(cookie_header) = &provider_config.cookie_header {
            provider_obj.set("cookieHeader", cookie_header.as_str())?;
        }
        if let Some(region) = &provider_config.region {
            provider_obj.set("region", region.as_str())?;
        }
        if let Some(workspace_id) = &provider_config.workspace_id {
            provider_obj.set("workspaceId", workspace_id.as_str())?;
        }
        if !provider_config.settings.is_empty() {
            let settings_obj = Object::new(ctx.clone())?;
            for (key, value) in &provider_config.settings {
                match value {
                    toml::Value::String(value) => settings_obj.set(key.as_str(), value.as_str())?,
                    toml::Value::Integer(value) => settings_obj.set(key.as_str(), *value)?,
                    toml::Value::Float(value) => settings_obj.set(key.as_str(), *value)?,
                    toml::Value::Boolean(value) => settings_obj.set(key.as_str(), *value)?,
                    toml::Value::Array(_) | toml::Value::Table(_) => {
                        let json = serde_json::to_string(value).unwrap_or_else(|_| "null".into());
                        let parsed: Value = ctx.json_parse(json)?;
                        settings_obj.set(key.as_str(), parsed)?;
                    }
                    toml::Value::Datetime(_) => {}
                }
            }
            provider_obj.set("settings", settings_obj)?;
        }
        probe_ctx.set("provider", provider_obj)?;
    }
    probe_ctx.set("app", app)?;
    globals.set("__usagestat_ctx", probe_ctx.clone())?;
    globals.set("__openusage_ctx", probe_ctx.clone())?;
    globals.set("__OPENUSAGE_PLUGIN_REGISTRATION_ID__", manifest.id.as_str())?;
    host_api::inject(
        ctx,
        &probe_ctx,
        &manifest.id,
        provider_config
            .and_then(|c| c.instance_id.as_deref())
            .unwrap_or(&manifest.id),
        provider_config,
        trigger,
        record,
    )?;
    Ok(())
}

/// The lines, and for each one its private notes for the hub.
fn parse_metrics(result: &Object<'_>) -> Result<(Vec<MetricLine>, Vec<hub::LineNote>), String> {
    let lines: Array = result
        .get("metrics")
        .or_else(|_| result.get("lines"))
        .map_err(|_| "missing metrics".to_string())?;
    let mut out = Vec::new();
    let mut notes = Vec::new();

    for idx in 0..lines.len() {
        let line: Object = lines
            .get(idx)
            .map_err(|_| format!("invalid metric at index {idx}"))?;
        let line_type: String = line.get("type").unwrap_or_default();
        let label: String = line.get("label").unwrap_or_default();
        let color = line.get::<_, String>("color").ok();
        let subtitle = line.get::<_, String>("subtitle").ok();

        match line_type.as_str() {
            "text" => out.push(MetricLine::Text {
                label,
                value: line.get::<_, String>("value").unwrap_or_default(),
                color,
                subtitle,
            }),
            "badge" => out.push(MetricLine::Badge {
                label,
                text: line.get::<_, String>("text").unwrap_or_default(),
                color,
                subtitle,
            }),
            "progress" => out.push(MetricLine::Progress {
                label,
                used: line.get::<_, f64>("used").unwrap_or(0.0),
                limit: line.get::<_, f64>("limit").unwrap_or(100.0),
                format: parse_progress_format(&line),
                resets_at: parse_optional_datetime(line.get::<_, String>("resetsAt").ok()),
                period_duration_ms: line.get::<_, u64>("periodDurationMs").ok(),
                detail: line.get::<_, String>("detail").ok(),
                color,
            }),
            "barChart" => {
                let (chart, errors) = parse_bar_chart_line(&line, idx, label, color);
                for message in errors {
                    out.push(metric_error(message));
                }
                if let Some(chart) = chart {
                    out.push(chart);
                }
            }
            _ => out.push(metric_error(format!(
                "unknown metric type at index {idx}: {line_type}"
            ))),
        }
        let note = hub::LineNote {
            id: line.get::<_, String>("id").ok(),
            estimated: line.get::<_, bool>("estimated").unwrap_or(false),
        };
        notes.resize(out.len(), note);
    }

    Ok((out, notes))
}

const MAX_BAR_CHART_POINTS: usize = 366;

fn parse_bar_chart_line<'js>(
    line: &Object<'js>,
    idx: usize,
    label: String,
    color: Option<String>,
) -> (Option<MetricLine>, Vec<String>) {
    let mut errors = Vec::new();
    let points_array: Array = match line.get("points") {
        Ok(points) => points,
        Err(_) => {
            errors.push(format!("barChart line at index {idx} missing points"));
            return (None, errors);
        }
    };

    let total_points = points_array.len();
    let scan_count = total_points.min(MAX_BAR_CHART_POINTS);
    if total_points > MAX_BAR_CHART_POINTS {
        log::warn!(
            "barChart line at index {idx} has {total_points} points; capping at {MAX_BAR_CHART_POINTS}"
        );
    }

    let mut points = Vec::new();
    for point_idx in 0..scan_count {
        let point: Object = match points_array.get(point_idx) {
            Ok(point) => point,
            Err(_) => {
                errors.push(format!(
                    "barChart line at index {idx} has invalid point at index {point_idx}"
                ));
                continue;
            }
        };

        let point_label = point.get::<_, String>("label").unwrap_or_default();
        let point_label = point_label.trim().to_string();
        if point_label.is_empty() {
            errors.push(format!(
                "barChart line at index {idx} has empty point label at index {point_idx}"
            ));
            continue;
        }

        let value: Value = match point.get("value") {
            Ok(value) => value,
            Err(_) => {
                errors.push(format!(
                    "barChart line at index {idx} point {point_idx} missing value"
                ));
                continue;
            }
        };
        let value = match value.as_number() {
            Some(value) if value.is_finite() && value >= 0.0 => value,
            _ => {
                errors.push(format!(
                    "barChart line at index {idx} point {point_idx} invalid value"
                ));
                continue;
            }
        };

        let value_label = string_value(point.get::<_, Value>("valueLabel").ok());

        points.push(BarChartPoint {
            label: point_label,
            value,
            value_label,
        });
    }

    if points.is_empty() {
        errors.push(format!("barChart line at index {idx} has no valid points"));
        return (None, errors);
    }

    (
        Some(MetricLine::BarChart {
            label,
            points,
            note: string_value(line.get::<_, Value>("note").ok()),
            color,
        }),
        errors,
    )
}

fn string_value(value: Option<Value<'_>>) -> Option<String> {
    let value = value?;
    if value.is_null() || value.is_undefined() {
        return None;
    }
    let value = value.as_string()?;
    let value = value.to_string().ok()?;
    let value = value.trim().to_string();
    (!value.is_empty()).then_some(value)
}

fn metric_error(message: impl Into<String>) -> MetricLine {
    MetricLine::Badge {
        label: "Error".to_string(),
        text: message.into(),
        color: Some("red".to_string()),
        subtitle: None,
    }
}

fn parse_progress_format(line: &Object<'_>) -> ProgressFormat {
    let Ok(format) = line.get::<_, Object>("format") else {
        return ProgressFormat::Percent;
    };
    let kind: String = format.get("kind").unwrap_or_else(|_| "percent".to_string());
    match kind.as_str() {
        "dollars" => ProgressFormat::Dollars,
        "count" => ProgressFormat::Count {
            suffix: format.get::<_, String>("suffix").unwrap_or_default(),
        },
        _ => ProgressFormat::Percent,
    }
}

fn parse_optional_datetime(value: Option<String>) -> Option<DateTime<Utc>> {
    value
        .as_deref()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|value| value.with_timezone(&Utc))
}

#[cfg(test)]
mod provider_sync_tests {
    use super::*;

    fn fixture(script: &str) -> LoadedProvider {
        LoadedProvider {
            manifest: serde_json::from_value(serde_json::json!({
                "id": "runtime-test", "name": "Runtime Test", "entry": "plugin.js"
            }))
            .unwrap(),
            dir: std::path::PathBuf::from("."),
            entry_script: script.to_string(),
        }
    }

    fn error_text(snapshot: &UsageSnapshot) -> &str {
        assert_eq!(snapshot.source.as_deref(), Some("error"), "{snapshot:?}");
        match &snapshot.metrics[0] {
            MetricLine::Badge { text, .. } => text,
            _ => panic!("expected error badge: {snapshot:?}"),
        }
    }

    #[test]
    fn readings_carry_private_notes_that_the_snapshot_does_not() {
        let script = |tail: &str| {
            format!(
                "globalThis.__usagestat_plugin = {{probe(ctx) {{
                   const key = ctx.host.account.key(['account-part', 'org-part']);
                   ctx.host.account.use(null, 'login');
                   ctx.host.account.use(key, 'login');
                   {tail}
                   const today = ctx.line.text({{label: 'Today', value: '$1'}});
                   today.estimated = true;
                   return {{lines: [
                     ctx.line.progress({{id: 'fable:primary', label: 'Fable', used: 1, limit: 100, format: {{kind: 'percent'}}}}),
                     today]}};
                 }}}};"
            )
        };
        let (snapshot, record) =
            probe_provider_recorded(&fixture(&script("")), "auto", None, ProbeTrigger::Scheduled);
        assert_eq!(
            record.account_key,
            hub::account_key("runtime-test", &["account-part", "org-part"])
        );
        assert_eq!(record.lines.len(), snapshot.metrics.len());
        assert_eq!(record.lines[0].id.as_deref(), Some("fable:primary"));
        assert!(!record.lines[0].estimated && record.lines[1].estimated);
        let public = serde_json::to_string(&snapshot).unwrap();
        let private = serde_json::to_string(&record).unwrap();
        for secret in ["account-part", "org-part", "login\""] {
            assert!(!public.contains(secret) && !private.contains(secret));
        }
        assert!(!public.contains(record.account_key.as_deref().unwrap()));
        assert!(!public.contains("estimated") && !public.contains("fable:primary"));

        // A probe that fails after finding its login still says whose it was.
        let (snapshot, failed) = probe_provider_recorded(
            &fixture(&script("throw new Error('offline');")),
            "auto",
            None,
            ProbeTrigger::Scheduled,
        );
        assert_eq!(snapshot.source.as_deref(), Some("error"));
        assert_eq!(failed.account_key, record.account_key);
        let (_, unknown) = probe_provider_recorded(
            &fixture(&script("ctx.host.account.use(undefined, 'login');")),
            "auto",
            None,
            ProbeTrigger::Scheduled,
        );
        assert_eq!(unknown.account_key, None);
        assert_eq!(unknown.credential, record.credential);
    }

    #[test]
    fn javascript_errors_include_type_and_plugin_location() {
        for script in [
            "globalThis.__usagestat_plugin = {probe(ctx) { ctx.host.missingFunction(); }};",
            "globalThis.__usagestat_plugin = {async probe(ctx) { await Promise.resolve(); ctx.host.missingFunction(); }};",
            "throw new TypeError('top-level fixture failure');",
            "globalThis.__usagestat_plugin = { probe: function( };",
        ] {
            let snapshot = probe_provider(&fixture(script), "auto", None);
            let message = error_text(&snapshot);
            assert!(
                message.contains("TypeError:") || message.contains("SyntaxError:"),
                "{message}"
            );
            assert!(message.contains("runtime-test/plugin.js:1"), "{message}");
        }
        let snapshot = probe_provider(
            &fixture(
                "globalThis.__usagestat_plugin={probe(){throw 'Your session expired. Sign in again.';}}",
            ),
            "auto",
            None,
        );
        assert_eq!(
            error_text(&snapshot),
            "Your session expired. Sign in again."
        );
    }

    #[test]
    fn native_and_async_error_wrappers_preserve_provider_states() {
        use usagestat_core::model::ProviderState;
        for (message, state) in [
            (
                "unsupported: Select a persistent store",
                ProviderState::Unsupported,
            ),
            ("missing-auth: Sign in first", ProviderState::MissingAuth),
            (
                "credential-malformed: Invalid credential file",
                ProviderState::CredentialMalformed,
            ),
            (
                "keychain read failed: credential-denied: Store locked",
                ProviderState::CredentialDenied,
            ),
            ("Probe timed out after 12 seconds", ProviderState::TimedOut),
        ] {
            for asynchronous in [false, true] {
                let body = if asynchronous {
                    "async probe(){await Promise.resolve();"
                } else {
                    "probe(){"
                };
                let script = format!(
                    "globalThis.__usagestat_plugin = {{{body}throw new Error({});}}}};",
                    serde_json::to_string(message).unwrap()
                );
                let snapshot = probe_provider(&fixture(&script), "auto", None);
                assert_eq!(snapshot.state, Some(state), "{snapshot:?}");
                assert_eq!(error_text(&snapshot), message);
            }
        }
    }

    fn antigravity(instance: &str) -> (LoadedProvider, ProviderConfig) {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/antigravity");
        let config = toml::from_str(&format!("id='antigravity'\ninstanceId='{instance}'")).unwrap();
        (crate::load_provider(&dir).unwrap(), config)
    }

    #[test]
    fn antigravity_reads_agy_usage_and_throttles_scheduled_probes() {
        crate::agy::tests::fake_agy(
            include_str!("../../../tests/fixtures/antigravity/agy-usage.json"),
            "",
            0,
        );
        let (provider, config) = antigravity("runtime-agy-throttle");
        let probe =
            |trigger| probe_provider_with_trigger(&provider, "auto", Some(&config), trigger);
        let first = probe(ProbeTrigger::Scheduled);
        assert_eq!(first.source.as_deref(), Some("cli"), "{first:?}");
        let labels: Vec<_> = first
            .metrics
            .iter()
            .map(|line| match line {
                MetricLine::Progress { label, used, .. } => format!("{label} {used}"),
                other => panic!("unexpected line {other:?}"),
            })
            .collect();
        assert_eq!(
            labels,
            [
                "Gemini 5h 25",
                "Gemini Weekly 50",
                "Other 5h 0",
                "Other Weekly 100"
            ]
        );
        let second = probe(ProbeTrigger::Scheduled);
        assert_eq!(
            crate::agy::tests::fake_runs(),
            1,
            "a scheduled probe within 5 minutes ran agy"
        );
        assert_eq!(second.fetched_at, first.fetched_at);
        probe(ProbeTrigger::Manual);
        assert_eq!(
            crate::agy::tests::fake_runs(),
            2,
            "a manual refresh must run agy"
        );
    }

    #[test]
    fn antigravity_reports_sign_in_and_update_errors_from_agy() {
        let (provider, config) = antigravity("runtime-agy-errors");
        for (stderr, state, message) in [
            (
                "Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.\n",
                usagestat_core::model::ProviderState::MissingAuth,
                "Sign in to Antigravity (run `agy`) to see limits.",
            ),
            (
                "Error: unexpected argument \"usage\".\n",
                usagestat_core::model::ProviderState::Failed,
                "Update Antigravity to 1.5.22 or newer to see limits.",
            ),
        ] {
            crate::agy::tests::fake_agy("", stderr, 1);
            let snapshot =
                probe_provider_with_trigger(&provider, "auto", Some(&config), ProbeTrigger::Manual);
            assert_eq!(snapshot.state, Some(state), "{snapshot:?}");
            assert!(error_text(&snapshot).ends_with(message), "{snapshot:?}");
        }
    }

    #[test]
    fn cached_snapshots_preserve_original_timestamp() {
        let provider = fixture(
            "globalThis.__openusage_plugin = { probe: function(ctx) { return { source: 'cached', fetchedAt: '2026-01-01T00:00:00Z', lines: [ctx.line.progress({label:'Session', used:12, limit:100})] }; } };",
        );
        let snapshot = probe_provider(&provider, "auto", None);
        assert_eq!(snapshot.source.as_deref(), Some("cached"));
        assert_eq!(
            snapshot.fetched_at,
            "2026-01-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        assert_eq!(snapshot.metrics.len(), 1);
    }

    #[test]
    fn structured_provider_settings_survive_native_injection() {
        let config: ProviderConfig = toml::from_str(
            r#"
            id = "runtime-test"
            [settings]
            sessionRoots = ["/selected/profile/sessions"]
            flags = { partial = true, count = 2 }
        "#,
        )
        .unwrap();
        let provider = fixture(
            "globalThis.__usagestat_plugin = {probe(ctx) { const s=ctx.provider.settings; if (!Array.isArray(s.sessionRoots) || !s.flags.partial || s.flags.count !== 2) throw 'Lost structured settings'; return {lines:[ctx.line.text({label:'Root',value:s.sessionRoots[0]})]}; }};",
        );
        let result = probe_provider(&provider, "auto", Some(&config));
        assert!(
            matches!(&result.metrics[0], MetricLine::Text { value, .. } if value == "/selected/profile/sessions"),
            "{result:?}"
        );
    }

    #[test]
    fn asynchronous_bundled_fetchers_run_in_the_native_engine() {
        let script = format!(
            r#"__usagestat_ctx.provider = {{apiKey:'fixture'}};
            __usagestat_ctx.host.http.request = function(req) {{
                if (req.headers.Authorization !== 'Bearer fixture') throw new Error('missing header');
                return {{status:200, headers:{{}}, bodyText:JSON.stringify({{object:'usage',
                  free_tokens:{{used_today:25, limit_per_day:100, remaining:75}}, plan:'Pro'}})}};
            }}; {}"#,
            include_str!("../../../plugins/xkiro/plugin.js")
        );
        let snapshot = probe_provider(&fixture(&script), "api", None);
        assert_eq!(
            snapshot.state,
            Some(usagestat_core::model::ProviderState::Ready),
            "{snapshot:?}"
        );
        assert_eq!(snapshot.plan.as_deref(), Some("Pro"));
        assert!(matches!(&snapshot.metrics[0], MetricLine::Progress { used, .. } if *used == 25.0));
    }

    #[test]
    fn new_api_fetchers_preserve_readback_values_in_native_quickjs() {
        let fixtures: serde_json::Map<String, serde_json::Value> = serde_json::from_str(
            include_str!("../../../tests/fixtures/bundled-api-readback.json"),
        )
        .unwrap();
        for (id, data) in fixtures {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../plugins")
                .join(&id);
            let mut provider = crate::loader::load_provider(&root).unwrap();
            let setup = format!(
                r#"
                const fixture={data};
                const host=__usagestat_ctx.host;
                __usagestat_ctx.nowIso='2026-09-05T12:00:00Z';
                host.http.request=req=>{{
                    if(req.url.endsWith('/organization')) return {{status:503,headers:{{}},bodyText:'optional unavailable'}};
                    if('{id}'==='futureagi' && req.headers['X-Secret-Key']!=='fixture-secondary') throw 'Missing secondary credential';
                    return {{status:200,headers:{{}},bodyText:JSON.stringify(req.url.endsWith('/usage/monthly') ? fixture.monthly : fixture.body)}};
                }};
            "#
            );
            provider.entry_script = setup + &provider.entry_script;
            let config: ProviderConfig = serde_json::from_value(serde_json::json!({
                "id":id,"apiKey":"fixture-key","workspaceId":data.get("scope"),
                "settings":data.get("settings").cloned().unwrap_or_else(||serde_json::json!({}))
            }))
            .unwrap();
            let snapshot = probe_provider(&provider, "api", Some(&config));
            assert_eq!(
                snapshot.state,
                Some(usagestat_core::model::ProviderState::Ready),
                "{id}: {snapshot:?}"
            );
            let label = data["label"].as_str().unwrap();
            if let Some(used) = data.get("used").and_then(serde_json::Value::as_f64) {
                assert!(snapshot.metrics.iter().any(|line| matches!(line,MetricLine::Progress{label:actual,used:value,..} if actual==label && *value==used)),"{id}: {snapshot:?}");
            } else {
                let expected = data["value"].as_str().unwrap();
                assert!(snapshot.metrics.iter().any(|line| matches!(line,MetricLine::Text{label:actual,value,..} if actual==label && value==expected)),"{id}: {snapshot:?}");
            }
        }
    }

    #[test]
    fn typesafe_browser_protection_is_failed_not_missing_auth() {
        let script = format!(
            r#"__usagestat_ctx.provider = {{cookieHeader:'session=fixture'}};
            __usagestat_ctx.host.http.request = function() {{
                return {{status:403, headers:{{'cf-mitigated':'challenge'}}, bodyText:'private-response'}};
            }}; {}"#,
            include_str!("../../../plugins/typesafe/plugin.js")
        );
        let snapshot = probe_provider(&fixture(&script), "web", None);
        assert_eq!(
            snapshot.state,
            Some(usagestat_core::model::ProviderState::Failed),
            "{snapshot:?}"
        );
        let json = serde_json::to_string(&snapshot).unwrap();
        assert!(json.contains("Cloudflare"), "{snapshot:?}");
        assert!(!json.contains("private-response"));
        assert!(!json.contains("expired"));
    }

    #[test]
    fn opaque_cookie_sessions_reject_invalid_native_scope_before_network() {
        let mut provider = fixture(
            r#"globalThis.__usagestat_plugin={probe(ctx){
            if (!ctx.host.http.cookieSessionAvailable) throw 'Missing configured session';
            for (const req of [{url:'https://foreign.example/api/me',cookieSession:'configured'},
                {url:'https://console.lithosai.cloud/api/me',cookieSession:'foreign-account'}]) {
                let denied=false;
                try {ctx.host.http.requestCookieSession({...req,method:'GET',headers:{}});} catch (_) {denied=true;}
                if (!denied) throw 'Cookie session scope was not enforced';
            }
            return {lines:[ctx.line.text({label:'Scope',value:'Verified'})]};
        }};"#,
        );
        provider.manifest.id = "lithosai".into();
        let config: ProviderConfig = toml::from_str("id='lithosai'\ncookieHeader='__Host-console_session=fixture; __Host-console_csrf=fixture'").unwrap();
        let snapshot = probe_provider(&provider, "web", Some(&config));
        assert_eq!(
            snapshot.state,
            Some(usagestat_core::model::ProviderState::Ready),
            "{snapshot:?}"
        );
    }

    #[test]
    fn new_cookie_provider_parsers_run_with_native_quickjs_wrappers() {
        for (id, source) in [
            (
                "lithosai",
                include_str!("../../../plugins/lithosai/plugin.js"),
            ),
            (
                "workbuddy",
                include_str!("../../../plugins/workbuddy/plugin.js"),
            ),
        ] {
            let script = format!(
                r#"
                __usagestat_ctx.host.http.requestCookieSession = req => {{
                    if (req.cookieSession !== 'configured' || req.headers.Cookie) throw 'Wrong opaque session';
                    const data = req.url.endsWith('/api/me') ? {{activeOrganization:{{id:'org_fixture'}},user:{{}}}} :
                        req.url.endsWith('/api/billing') ? {{balanceNanos:5000000000,hasCard:false,onHold:false}} :
                        req.url.endsWith('summary') ? {{code:0,data:{{Packages:[{{CapacityUnit:'credits',CycleTotalCapacity:'100',CycleRemainCapacity:'75'}}]}}}} : null;
                    return {{status:data?200:503,headers:{{}},bodyText:JSON.stringify(data)}};
                }}; {}"#,
                source
            );
            let mut provider = fixture(&script);
            provider.manifest.id = id.into();
            let config: ProviderConfig =
                toml::from_str(&format!("id='{id}'\ncookieHeader='session=fixture'")).unwrap();
            let snapshot = probe_provider(&provider, "web", Some(&config));
            assert_eq!(
                snapshot.state,
                Some(usagestat_core::model::ProviderState::Ready),
                "{snapshot:?}"
            );
            if id == "lithosai" {
                assert!(snapshot.metrics.iter().any(|line| matches!(line,MetricLine::Text{label,value,..} if label=="Balance" && value=="USD 5.00")));
            } else {
                assert!(
                    matches!(&snapshot.metrics[0],MetricLine::Progress{used,..} if *used==25.0)
                );
            }
        }
    }

    #[test]
    fn museai_discovery_and_action_storage_run_without_intl_or_browser_import() {
        let source = format!(
            r#"
            const action='a'.repeat(40), writes=[];
            const host=__usagestat_ctx.host;
            host.fs.readTextLimited=()=>{{throw 'No saved action';}};
            host.fs.exists=()=>false;
            host.fs.writeText=(_path,raw)=>writes.push(JSON.parse(raw));
            host.http.request=req=>{{
                let body;
                if(req.method==='POST') {{
                    if(req.headers['Next-Action']!==action || req.headers.Cookie!=='session=fixture') throw 'Wrong action/session';
                    body='1:'+JSON.stringify({{success:true,subscription:{{usage:{{percentUsed:35}},tier:{{name:'Fixture Pro'}}}}}});
                }} else if(req.url.endsWith('/')) body='<script src="/_next/static/chunks/app.js"></script>';
                else if(req.url.endsWith('app.js')) {{
                    if(req.headers.Cookie) throw 'Cookie on static code discovery';
                    body='.A(123).then(({{SettingsX}})=>{{}});[123,e=>{{e.v(e=>Promise.all(["static/chunks/settings.js"]))';
                }} else body='"'+action+'",x,y,"fetchSubscriptionAction"';
                return {{status:200,headers:{{}},bodyText:body}};
            }};
            {}
            const probe=globalThis.__usagestat_plugin.probe;
            globalThis.__usagestat_plugin.probe=async ctx=>{{
                const result=await probe(ctx);
                if(JSON.stringify(writes)!==JSON.stringify([{{actionID:action}}])) throw 'Unexpected persisted data';
                return result;
            }};
        "#,
            include_str!("../../../plugins/museai/plugin.js")
        );
        let mut provider = fixture(&source);
        provider.manifest.id = "museai".into();
        let config: ProviderConfig =
            toml::from_str("id='museai'\ncookieHeader='session=fixture'").unwrap();
        let snapshot = probe_provider(&provider, "web", Some(&config));
        assert_eq!(
            snapshot.state,
            Some(usagestat_core::model::ProviderState::Ready),
            "{snapshot:?}"
        );
        assert!(
            matches!(&snapshot.metrics[0],MetricLine::Progress{used,period_duration_ms,..} if *used==35.0 && *period_duration_ms==Some(604800000))
        );
    }

    #[test]
    fn rejected_async_probes_preserve_typed_errors_and_do_not_poison_retries() {
        let provider = fixture(
            "globalThis.__usagestat_plugin = {probe: async function() { await Promise.resolve(); throw {code:'missing-auth',message:'Sign in to the selected account.'}; }};",
        );
        let snapshot = probe_provider(&provider, "auto", None);
        assert_eq!(
            snapshot.state,
            Some(usagestat_core::model::ProviderState::MissingAuth)
        );
        let good = fixture(
            "globalThis.__usagestat_plugin = {probe: async function(ctx) { await Promise.resolve(); return {lines:[ctx.line.text({label:'Status',value:'Ready'})]}; }};",
        );
        assert_eq!(
            probe_provider(&good, "auto", None).state,
            Some(usagestat_core::model::ProviderState::Ready)
        );
    }

    #[test]
    fn future_and_invalid_cache_dates_use_probe_time() {
        for date in ["invalid", "2999-01-01T00:00:00Z", "1970-01-01T00:00:00Z"] {
            let before = Utc::now();
            let provider = fixture(&format!(
                "globalThis.__openusage_plugin = {{ probe: function(ctx) {{ return {{ fetchedAt: '{date}', lines: [ctx.line.text({{label:'Status',value:'Ready'}})] }}; }} }};"
            ));
            let snapshot = probe_provider(&provider, "auto", None);
            assert!(snapshot.fetched_at >= before && snapshot.fetched_at <= Utc::now());
        }
    }

    #[test]
    fn crypto_and_url_validation_are_available_in_quickjs() {
        let provider = fixture(
            "globalThis.__openusage_plugin = { probe: function(ctx) { return { lines: [ctx.line.text({label:'Fingerprint',value:ctx.host.crypto.sha256('abc')}), ctx.line.text({label:'URL',value:ctx.host.http.validateBaseUrl('http://[::1]:8080/v1/',true)})] }; } };",
        );
        let snapshot = probe_provider(&provider, "auto", None);
        assert_ne!(snapshot.source.as_deref(), Some("error"));
        assert!(
            matches!(&snapshot.metrics[0], MetricLine::Text { value, .. } if value == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert!(
            matches!(&snapshot.metrics[1], MetricLine::Text { value, .. } if value == "http://[::1]:8080/v1")
        );
    }
}
