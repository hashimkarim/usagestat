# AI Usage CLI

`usagestat` is a scriptable command line interface for discovering provider
plugins, probing live usage, checking provider status pages, exporting usage
snapshots, and managing backend config/cache state.

This reference describes the current source checkout. See the
[installation guide](installation.md) for published packages and setup.

The CLI is intended to grow into a superset of CodexBar's CLI capabilities.
`usage`, `status`, `cost`, `config`, and `cache` mirror CodexBar's command
families where the backend already has equivalent data.

Use `usagestat capabilities --json` to discover implemented platform features,
or `usagestat doctor --json` to diagnose configuration, resources, helper
discovery and native service health without probing credentials or changing
settings. See the [capabilities and diagnostics contract](capabilities.md).

Future provider UX work should consider standardizing common usage-window
labels and ordering across plugins. CodexBar tracks this as a low-priority
polish item so providers with comparable limits are easier to scan side by
side, while still allowing provider-specific labels for balances, credits, and
model-specific quota pools.

## Running The CLI

For packaged installs, bundled provider resources, upgrades, and removal, start
with the [installation guide](installation.md). The commands below are useful
when developing from a checkout.

From a checkout, run the binary through Cargo:

```bash
cargo run -p usagestat-cli -- list
```

For repeated use, build or install the CLI and then run `usagestat` directly:

```bash
cargo build -p usagestat-cli
./target/debug/usagestat list
```

```bash
cargo install --path crates/usagestat-cli
usagestat list
```

That `cargo install` command installs only the CLI. Use the
[complete source installation](installation.md#from-source) or a dev installer
to install the daemon and plugins as well.

When running through Cargo, everything after `--` is passed to `usagestat`.

## Optional background daemon

On Linux with a systemd user session, install or build both binaries to enable
automatic startup at login:

```bash
cargo build -p usagestat-cli -p usagestat-daemon
./target/debug/usagestat daemon enable
./target/debug/usagestat daemon status
./target/debug/usagestat daemon disable
```

`enable` starts the daemon now and registers the native per-user login service:
systemd on Linux, a LaunchAgent on macOS, or an interactive-user scheduled task on
Windows. Native desktop session qualification remains pending. The dashboard at `http://127.0.0.1:6736/dashboard` and native
API serve all enabled providers. Startup checks the daemon's `/health` endpoint.
Repeating `enable` restarts with the selected settings and remembers the last
T3 mode. `disable` stops the daemon and turns autostart off, preserving that
mode and its key. `status` supports `--json`. Regular CLI usage does not
enable or start the service.

`daemon unregister` stops and removes only the managed login registration.
It retains the saved owner/binary/key paths, T3 mode, config, history and credentials
for recovery or reinstallation. It does not remove the executable package or kill
an independently started foreground daemon. Unmanaged service files/tasks are
rejected before removal. Repeating it is safe after successful removal. Installers
can discover this command through the `daemon.unregister` capability.

`daemon stop` pauses an already registered daemon; `daemon start` starts it again.
Both preserve login startup. `daemon autostart on|off` changes login startup while
preserving whether the daemon is running. These commands require an existing
managed registration and retain T3 mode, key paths, ownership and provider settings.
Installers can discover this support through `daemon.independentControls` and
restore `running` and `autostart` from `daemon status --json` independently after
an upgrade or rollback. `enable` and `disable` retain their combined behavior.

`daemon relocate [--binary PATH]` updates a registered installation when a package
manager moves it to another retained version under the same owner. It replaces
recognized bundled resource paths and preserves custom paths, provider environment,
config/key locations, T3 mode and both running/login preferences. The new CLI and
daemon versions must match. Keep the previous package until this command succeeds.
The operation records a private recovery journal before changing service state;
a failed launch restores the previous registration/settings and verifies its old
backend version. `daemon recover` resumes recovery after interruption. Other daemon
mutations refuse a pending relocation; status remains available. A changed external
owner/settings record is preserved for manual recovery. Repeating a completed
relocation is safe. This command relocates saved paths; the owning installer must
handle executable replacement in place. See the [Homebrew upgrade procedure](macos-distribution.md).

T3 compatibility is a separate opt-in:

```bash
usagestat daemon t3 auto
usagestat daemon enable
usagestat daemon key
usagestat daemon t3 off
```

`t3 auto` exposes the compatibility endpoint whenever the daemon runs and
generates a private management key if missing. `t3 off` keeps the bridge
disabled. `key` prints the key for T3 Code's Add hub dialog. These modes do not
detect T3 or start the daemon themselves. They preserve the service's bind
address, binary, config, plugin paths, and autostart setting. A running daemon
restarts to apply a mode change; a stopped daemon stays stopped.

Plain `enable` uses the last T3 mode, including after a full `disable`.
The preference is stored in `daemon.json` in the [native config directory](platform-support.md#filesystem-and-profiles)
(respecting overrides and the dev profile). You can set it before first enabling
the daemon. T3 starts off by default; a retained key alone does not enable it.
When T3 is off, startup neither creates nor reads that key. Managed services
ignore `USAGESTAT_MANAGEMENT_KEY` in their environment so the saved mode
controls the bridge. Older saved boolean settings migrate to `auto` or `off`.

`daemon status` distinguishes the saved mode from local connection availability:

```text
T3: auto · available
T3: auto · unavailable (daemon stopped)
T3: auto · unavailable (bridge not responding)
T3: off
```

Availability requires an authenticated response from the local quota endpoint.
JSON output exposes `t3Mode` (`auto` or `off`) and `t3Available` separately.
The earlier shortcuts remain: `enable --t3` starts the daemon with mode `auto`,
`disable --t3` selects `off`, and `toggle --t3` switches between the two modes.

The daemon defaults to `127.0.0.1:6736`. Set `daemon enable --bind ADDRESS:PORT`
or `--binary /path/to/usagestatd` when needed. Global `--config` and `--plugin-dir`
options apply to the installed service, with their paths resolved at setup time.
The dev installers include both binaries; use `usagestat-dev daemon enable` for
the separate `usagestat-dev.service` and dev profile.

See [T3 Code setup](t3-code.md) for connection details and current T3 limitations.

## Open the dashboard

```bash
usagestat dashboard
usagestat dashboard --url
usagestat dashboard --json
```

`dashboard` opens the native usage dashboard in your default browser after
checking that the daemon responds. It uses the managed service's bind address,
or `127.0.0.1:6736` when no managed service is configured. Wildcard bind
addresses resolve to loopback. Use `--bind ADDRESS:PORT` for a manually started
daemon at another address.

If the daemon is stopped, the command prints startup guidance. It does not
enable autostart or change T3's mode. `--url` prints only the link, including
while the daemon is stopped; `--json` emits `{"dashboardUrl":"..."}`. Both skip
the browser and health check, so they work over SSH. The dev CLI resolves its
own service settings with `usagestat-dev dashboard`.

The source dashboard's **Settings** tab controls provider visibility, order,
display names, summary quotas and appearance independently of UsageStat Bar.
See [dashboard settings](dashboard-settings.md) for persistence and import/export.
The existing published v2.0.0 archive predates this settings page.

The dashboard's **History** tab shows saved daily token and cost trends across
providers, including providers that are no longer enabled. Filter by provider,
choose 7, 30, 90, or 365 days, month-to-date, all saved history, or custom dates,
and group the chart by day, Monday-based week, or month. **Export selected CSV** downloads the
daily rows for that provider and date range, regardless of chart grouping.

Totals are compared with the immediately preceding period of the same length.
Ranges use UTC calendar dates, include both endpoints, and include today's
partial activity. Recorded-day counts show coverage; missing records are gaps,
not recorded zero usage. A comparison is unavailable if either period has no
records. An increase from zero is labeled without inventing a percentage.

Daily reports are saved in `~/.local/share/usagestat/usage_daily.json` (or the
equivalent XDG data directory) when supported providers read local usage logs.
Run `usagestat usage` or keep the daemon running to collect available reports.
Only providers with daily reports contribute to spend and token totals. Costs
may be API-equivalent estimates, not subscription charges. `costKnown` and
`tokensKnown` distinguish complete values from partial/unavailable readings.
The dashboard shows `Unpriced`, `Unknown`, or a `+` suffix rather than treating
unavailable pricing as a known zero; older reports without these flags keep
their original interpretation.
Quota-only providers retain their snapshot charts in the provider tab.
Repeated polling snapshots are never added together to calculate daily spend
or token totals. History stays on the daemon's machine; this view does not
combine records from other servers.

The Used/Remaining selector applies to quota meters, not token or spend history.
History day breakdowns initially show 30 rows and can expand to the full
selected period. Display preferences can be exported/imported as bounded JSON;
credentials, API endpoints, and provider configuration are not exported.

Additional read-only daemon endpoints:

```text
GET /v1/history/daily/<provider>/<period>
GET /v1/icons/<provider>
GET /metrics
```

History periods accept `month`, `all`, or a day count from 1 to 36600. Icons use
resolved provider metadata (including custom overrides). Prometheus output
includes provider health, quota ratios, and fetch/reset timestamps, without
account names, credentials, or diagnostic messages in metric labels.

## Quick Start

List discovered providers:

```bash
usagestat list
```

List enabled/disabled state for specific providers:

```bash
usagestat list claude codex
```

Check live status pages for specific providers:

```bash
usagestat status claude codex
```

Probe every enabled provider:

```bash
usagestat usage
```

Probe one provider:

```bash
usagestat usage claude
usagestat usage --provider claude
```

Claude's automatic source can also use fresh, account-verified Claude Code quota
observations and a standalone no-prompt CLI fallback. See
[Claude quota sources](claude-usage.md) for freshness, cooldown, and platform
limitations. No T3 or status-line integration is required.

Probe multiple providers:

```bash
usagestat usage claude codex gemini
```

Emit JSON for scripts:

```bash
usagestat --json usage claude
```

Save a history record while probing:

```bash
usagestat usage claude --save
```

Export current live data as CSV:

```bash
usagestat export --format csv
```

Export saved history:

```bash
usagestat export --from-file ~/.local/share/usagestat/history.jsonl --format csv
```

Validate or dump config:

```bash
usagestat config validate
usagestat config dump
```

Import ChatGPT/OpenAI browser cookies for Codex web usage:

```bash
usagestat auth import-cookies --provider codex --format json
```

## Global Options

Global options can be placed before or after the subcommand.

```text
--json              Print JSON when the command supports it.
--json-only         CodexBar-compatible alias for --json.
--pretty            Accepted; JSON is currently pretty-printed by default.
--json-output       Accepted CodexBar-compatible structured log flag.
--log-level <LEVEL> Accepted CodexBar-compatible log-level flag.
-v, --verbose       Accepted CodexBar-compatible verbose flag.
--no-color          Disable ANSI colors in text output.
--plain             Use plain text instead of tables.
--config <PATH>     Read config from a custom TOML file.
--plugin-dir <DIR>  Add a plugin discovery directory. May be repeated.
--all               Include disabled providers.
-h, --help          Show help.
-V, --version       Show version.
```

Examples:

```bash
usagestat --config ./config.toml list
usagestat --plugin-dir ./plugins --plugin-dir ~/usagestat-plugins list
usagestat --all probe openrouter
```

## Commands

### `usage`

Runs provider plugins and prints live usage snapshots.

```bash
usagestat usage [PROVIDER_IDS]...
```

If no provider IDs are supplied, `usage` runs every enabled provider. Each
provider has its own timeout. The default timeout is 120 seconds.

```bash
USAGESTAT_PROBE_TIMEOUT_SEC=30 usagestat usage claude
```

Options:

```text
--save              Append results to ~/.local/share/usagestat/history.jsonl.
--status            Fetch provider status-page state and include it with output.
--provider <ID>     Provider to query. Also accepts all enabled providers, or both.
--format text|json  Output format.
--source <SOURCE>   Compatibility option: auto|web|cli|oauth|api|local.
--web               Alias for --source web.
--account <LABEL>   Accepted for compatibility; routing is not implemented yet.
--account-index <N> Accepted for compatibility; routing is not implemented yet.
--all-accounts      Accepted for compatibility; routing is not implemented yet.
```

`--source` is accepted so scripts can use the CodexBar-style shape, but source
selection is currently implemented inside provider plugins. Native Rust
providers should make this a strict provider fetch-mode selector.

CodexBar provider aliases are accepted where plugin IDs differ:

```text
opencodego -> opencode-go
kimik2     -> kimi-k2
jetbrains  -> jetbrains-ai-assistant
z-ai       -> zai
```

Examples:

```bash
usagestat usage
usagestat --provider claude
usagestat --format json --provider all
usagestat usage claude codex
usagestat usage --provider all
usagestat usage --provider both
usagestat --json usage gemini
usagestat usage claude --save
usagestat usage claude --status
```

### `probe`

Alias-compatible usage probing command. It supports the same options as
`usage`.

```bash
usagestat probe [PROVIDER_IDS]...
```

### `list`

Shows every discovered provider and whether it is enabled by config.

```bash
usagestat list
usagestat list claude codex
usagestat list --plain
usagestat list --json
```

This command does not contact provider APIs. It only loads plugin manifests and
config. Pass provider IDs to show only those providers.

### `status`

Fetches provider status-page state without probing usage.

```bash
usagestat status [PROVIDER_IDS]...
```

The command uses `Status` links in plugin manifests and reads the common
Statuspage endpoint at `/api/v2/status.json`.

```bash
usagestat status claude codex
usagestat status --provider claude
usagestat status claude codex --plain
usagestat status claude codex --json
```

### `cost`

Prints Claude/Codex local cost and token summaries. JSON mode first reads the
saved daily ledger, supporting every provider that has written daily reports,
and falls back to local Claude/Codex collection when no saved rows exist.
`--from-file` reads exported snapshot history instead.

```bash
usagestat cost [PROVIDER_IDS]...
```

Options:

```text
--format text|json|csv   Output format. Defaults to text.
--from-file <PATH>       Read JSONL history instead of probing live.
--refresh                Accepted for compatibility.
--days <N>               JSON daily report window (default 30).
--period <PERIOD>        JSON daily report: month, all, or 1..36600 days.
```

Local live collection supports `claude` and `codex`. JSON reports use the daemon's
saved history. For a provider the daemon has never summarized they run ccusage,
which rereads every session log, and reuse that result for an hour. JSON reports with no explicit
provider include these plus provider IDs present in the daily ledger. Text/CSV
local collection retains its existing Claude/Codex scope. `--period` requires
JSON mode and cannot be combined with `--from-file`. A selected period with no
saved rows returns an empty daily report rather than relabeling unavailable
history as recorded zero usage.

```bash
usagestat cost claude codex
usagestat cost --provider claude
usagestat --json cost deepseek --period month
usagestat --json cost --period all
usagestat cost --from-file ~/.local/share/usagestat/history.jsonl --format csv
```

### `export`

Exports either live probe results or records from a saved JSONL history file.

```bash
usagestat export [PROVIDER_IDS]...
```

Options:

```text
--format json|csv        Output format. Defaults to json.
--from-file <PATH>       Read JSONL history instead of probing live.
```

When `--from-file` is used, provider IDs filter the file contents:

```bash
usagestat export --from-file ~/.local/share/usagestat/history.jsonl claude codex
```

CSV output columns:

```text
ts,provider_id,display_name,plan,primary_percent,input_tokens,output_tokens,cost,reset_time
```

Examples:

```bash
usagestat export --format json
usagestat export claude --format csv
usagestat export --from-file ~/.local/share/usagestat/history.jsonl --format csv
```

### `plugin validate`

Loads all discovered plugin manifests and reports the providers that can be
validated by the loader.

```bash
usagestat plugin validate
usagestat plugin validate --json
```

This is useful after adding a plugin directory or editing a manifest.

### `config validate`

Parses the configured TOML file and reports success. Parse errors are reported
before the command runs.

```bash
usagestat config validate
usagestat config validate --json
```

### `config dump`

Prints the normalized config as JSON.

```bash
usagestat config dump
```

### `cache clear`

Clears backend cache files.

```bash
usagestat cache clear --snapshots
usagestat cache clear --history
usagestat cache clear --cookies
usagestat cache clear --cost
usagestat cache clear --cookies --provider claude
usagestat cache clear --all
usagestat cache clear --all --json
```

Current backend caches:

```text
snapshots   ~/.local/share/usagestat/snapshots.json
history     ~/.local/share/usagestat/history.jsonl
```

### `auth import-cookies`

Imports browser cookies into a raw `Cookie` header suitable for `cookieHeader`
config fields. The command currently supports Codex/OpenAI cookies from
Chromium-family browser profiles on Linux: Chrome, Brave, and Chromium.

```bash
usagestat auth import-cookies --provider codex --format json
```

The importer copies locked SQLite cookie databases to a temporary directory
before reading, tries Linux Secret Service through `secret-tool`, and falls back
to Chromium's legacy `peanuts` key where applicable. Cookie values are only
printed in the success payload.

Successful JSON output:

```json
{
  "providerId": "codex",
  "cookieHeader": "name=value; other=value",
  "source": "chrome",
  "profile": "Default"
}
```

If no usable ChatGPT/OpenAI session cookie is found, the command exits non-zero:

```json
{
  "error": "SESSION_NOT_FOUND",
  "message": "No usable ChatGPT/OpenAI browser cookies found."
}
```

## Plugin Discovery

Plugins are discovered in this order:

1. Directories passed with `--plugin-dir`
2. `pluginDirs` from the config file
3. `USAGESTAT_PLUGIN_DIR`
4. `~/.config/usagestat/plugins`
5. `./plugins`

Duplicate directory paths are ignored after their first occurrence.

When running `usagestat` outside the repository, `./plugins` is relative to your
current shell directory. For an installed user-local binary, either copy plugins
to `~/.config/usagestat/plugins`, set `USAGESTAT_PLUGIN_DIR`, or add the repo's
plugin directory to config:

```toml
pluginDirs = ["/mnt/shared/Git/usagestat/plugins"]
```

## Config

The default config path is:

```text
~/.config/usagestat/config.toml
```

Minimal example:

```toml
refreshSec = 60
pluginDirs = ["/path/to/more/plugins"]

[[providers]]
id = "mock"
enabled = true

[[providers]]
id = "openrouter"
enabled = true
```

Provider entries override the plugin manifest default. Use this to disable a
provider that is enabled by default, or to enable one that is disabled by
default.

```toml
[[providers]]
id = "claude"
enabled = false

[[providers]]
id = "openrouter"
enabled = true
```

Provider entries can also carry the richer provider-page model used by desktop
frontends:

```toml
[[providers]]
id = "claude"
instanceId = "claude-web"
tabParent = "claude"
displayName = "Claude Web"
enabled = true
source = "web" # auto | web | cli | oauth | api | local | custom
cookieHeader = "sessionKey=..."

[[providers]]
id = "openai-api"
instanceId = "openai-api-eu"
displayName = "OpenAI API EU"
enabled = true
source = "api"
apiKey = "sk-..."
region = "eu"
workspaceId = "workspace-123"

[[providers]]
id = "custom"
instanceId = "local-script"
displayName = "Local Usage Script"
enabled = true
source = "custom"
customCommand = "/path/to/usage-script --json"
settings.project = "my-project"
```

Supported provider config fields:

```text
id              Provider plugin id.
instanceId      Stable key for multiple instances of the same provider.
tabParent       Optional parent/group id for child sources under one tab.
displayName     User-facing label override.
enabled         Whether this provider instance should be probed by default.
source          auto, web, cli, oauth, api, local, or custom.
customCommand   Command for custom command-backed providers.
apiKey          Common API-key credential field.
cookieHeader    Common browser/session cookie field.
region          Common region field.
workspaceId     Common workspace/project field.
settings        Provider-specific TOML table for extra fields.
```

The current probe implementation still selects providers by plugin `id`, so
multiple instances and source-specific routing are schema-supported but not fully
executed yet.

## Event hooks

The daemon can run a command and/or POST a webhook when a provider event
happens, so a headless daemon can alert without the dashboard open. Add one
`[[hooks]]` table per hook to `config.toml`; edits are picked up on the next
poll.

```toml
[[hooks]]
events = ["quota_threshold", "quota_reset"]
providers = ["claude", "codex"]          # optional; plugin or instance ids
thresholds = [80, 95]                    # optional; default 75, 90, 100
command = ["notify-send", "usagestat"]   # argv, run without a shell
timeoutSec = 10                          # optional; 1-60, default 10

[[hooks]]
events = ["provider_failing", "provider_recovered"]
url = "https://hooks.example.com/usagestat"
headers = { Authorization = "Bearer ..." }
```

Events:

```text
quota_threshold     A quota metric's used percent crossed a threshold upward.
                    One event names the highest threshold crossed; it fires
                    again only after usage falls 5 points below it.
quota_reset         Used percent dropped by 20 points or more, or the reset
                    time passed and usage fell. Suppresses threshold events
                    in the same poll.
provider_failing    A working provider returned an error or auth state.
provider_recovered  A failing provider returned usable data again.
budget_threshold    A [[budgets]] entry's month-to-date spend crossed one of
                    the hook's thresholds (percent of the budget). Fires once
                    per threshold per UTC month. Carries project, budgetUsd
                    and spentUsd.
quota_forecast      At its average rate so far, a quota window runs out
                    before it resets. Fires once per window (re-armed by
                    quota_reset) and never in the first 5% or 10 minutes of
                    a window. Carries exhaustsAt.
```

Events come only from fresh probes. The first observation after daemon start
(or after a hook is edited) sets a baseline and never fires; cached snapshots,
`no-data` and `unsupported` states are ignored.

Each event is a JSON document (schema `usagestat.hook-event.v1`) with
`event`, `providerId`, `pluginId`, `displayName`, `metric`, `usedPercent`,
`previousPercent`, `threshold`, `resetsAt`, `exhaustsAt`, `project`,
`budgetUsd`, `spentUsd`, `state`, `previousState` and `timestamp`; absent fields are omitted. Webhooks receive it as the POST body
(`content-type: application/json`, no redirects; any non-2xx status is a
failure). Commands receive it on stdin (Unix) and in `USAGESTAT_PAYLOAD`, with
the fields also as `USAGESTAT_EVENT`, `USAGESTAT_PROVIDER`, `USAGESTAT_PLUGIN`,
`USAGESTAT_METRIC`, `USAGESTAT_USED_PERCENT`, `USAGESTAT_PREVIOUS_PERCENT`,
`USAGESTAT_THRESHOLD`, `USAGESTAT_RESETS_AT`, `USAGESTAT_EXHAUSTS_AT`,
`USAGESTAT_PROJECT`, `USAGESTAT_BUDGET_USD`, `USAGESTAT_SPENT_USD`,
`USAGESTAT_STATE`,
`USAGESTAT_PREVIOUS_STATE` and `USAGESTAT_TIMESTAMP`. Commands otherwise inherit
the daemon environment, without `USAGESTAT_MANAGEMENT_KEY`. A bare program
name is looked up in `USAGESTAT_HELPER_PATH` (or `PATH`), which also becomes
the command's `PATH`; prefer absolute paths under a system service.

Hooks run on two background workers with a bounded queue, so they never delay
polling; events are dropped with a warning when the queue is full. A command
that outlives its timeout is killed with its process tree. Failures are logged
at warn level by hook index and program name; URLs, arguments and header
values are never logged. An invalid hook entry is skipped with a warning and
does not affect the rest of the configuration.

### Budgets

Budgets are optional monthly limits on API-equivalent local agent spend
(Claude Code, Codex, Gemini CLI and Amp logs), per project or overall. They
cost nothing until a hook subscribes to `budget_threshold`; then the daemon
sums the current UTC month after each poll.

```toml
[[budgets]]
project = "usagestat"        # as `usagestat project` names it; omit for all usage
monthlyUsd = 50
sources = ["claude", "codex"] # optional; default every local source

[[hooks]]
events = ["budget_threshold"]
thresholds = [80, 100]        # percent of the budget
command = ["notify-send", "usagestat budget"]
```

`usagestat project` shows the month's spend against the project's budget.
A hook's `providers` list does not filter budget events; use a budget's
`sources` instead.

Send a sample payload (marked `"test": true`) to every enabled hook
subscribed to an event:

```bash
usagestat hooks test quota_threshold
usagestat hooks test provider_failing --provider claude --json
```

The command exits non-zero if any hook fails.

## Provider Authentication

Most providers read credentials from the same local files used by their own
CLIs or apps. Some providers also support environment variables. Common examples
include:

```text
CLAUDE_AI_SESSION_KEY      Claude web sessionKey cookie fallback.
CLAUDE_WEB_SESSION_KEY     Alias for CLAUDE_AI_SESSION_KEY.
COPILOT_API_TOKEN          GitHub Copilot API token.
GITHUB_TOKEN               GitHub token fallback for Copilot.
GH_TOKEN                   GitHub token fallback for Copilot.
OPENROUTER_API_KEY         OpenRouter API key.
ARK_API_KEY                Doubao / Volcengine API key.
DOUBAO_API_KEY             Doubao API key alias.
VOLCENGINE_API_KEY         Doubao API key alias.
MISTRAL_COOKIE             Mistral web cookie.
OLLAMA_COOKIE              Ollama web cookie.
```

If a probe reports that it is not logged in, authenticate with that provider's
official CLI/app first or set the documented environment variable for the
plugin.

## Scripting

Use `--json` for complete normalized snapshots:

```bash
usagestat --json usage claude | jq '.[0].metrics'
```

Use `export` for one flat record per provider snapshot:

```bash
usagestat export claude codex --format csv > usage.csv
```

Use `probe --save` from cron or systemd timers, then export historical records:

```bash
usagestat usage claude codex --save
usagestat export --from-file ~/.local/share/usagestat/history.jsonl --format json
```

## CodexBar CLI Parity

Implemented command families:

```text
CodexBar usage          usagestat usage / usagestat probe
CodexBar usage --status usagestat usage --status, or usagestat status
CodexBar cost           usagestat cost, backed by normalized snapshots/history
CodexBar config validate usagestat config validate
CodexBar config dump    usagestat config dump
CodexBar cache clear    usagestat cache clear
```

Known gaps that need native backend work:

```text
Strict --source selection per provider
Token account routing: --account, --account-index, --all-accounts are accepted but not wired yet
Native Claude/Codex local cost log scanning
Provider debug flags such as --web-debug-dump-html and provider-specific plan/API dumps
CodexBar config import/migration from ~/.codexbar/config.json
Cookie cache clearing is accepted but no backend cookie cache exists yet
```

## Troubleshooting

Show discovered providers and enabled state:

```bash
usagestat list --all
```

Validate plugin manifests:

```bash
usagestat plugin validate
```

Use a shorter timeout while debugging a slow provider:

```bash
USAGESTAT_PROBE_TIMEOUT_SEC=10 usagestat usage claude
```

Probe a disabled provider explicitly:

```bash
usagestat --all usage openrouter
usagestat --all --provider openrouter
```

Run with a known plugin directory:

```bash
usagestat --plugin-dir ./plugins list
```
