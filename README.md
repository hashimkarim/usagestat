# usagestat

Track AI provider quotas, token usage, and costs through a scriptable CLI,
a local dashboard, and an HTTP API.

Read the [privacy policy](PRIVACY.md) for credential access, local storage,
network requests, API exposure and deletion controls.

<p>
  <a href="https://github.com/hashimkarim/usagestat/releases/tag/v2.0.0-alpha.4"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/Preview-v2.0.0--alpha.4-B45309.svg?variant=outline&amp;size=sm&amp;logo=github&amp;mode=dark">
    <img alt="v2.0.0-alpha.4 backend preview" src="https://shieldcn.dev/badge/Preview-v2.0.0--alpha.4-B45309.svg?variant=outline&amp;size=sm&amp;logo=github&amp;mode=light">
  </picture></a>
  <a href="https://github.com/Hashim-K/usagestat/releases/latest"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/Hashim-K/usagestat/release.svg?variant=outline&amp;size=sm&amp;logo=github&amp;mode=dark">
    <img alt="Latest release" src="https://shieldcn.dev/github/Hashim-K/usagestat/release.svg?variant=outline&amp;size=sm&amp;logo=github&amp;mode=light">
  </picture></a>
  <a href="https://aur.archlinux.org/packages/usagestat-bin"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/AUR-package-1793D1.svg?variant=outline&amp;size=sm&amp;logo=archlinux&amp;mode=dark">
    <img alt="AUR: usagestat-bin" src="https://shieldcn.dev/badge/AUR-package-1793D1.svg?variant=outline&amp;size=sm&amp;logo=archlinux&amp;mode=light">
  </picture></a>
  <a href="https://github.com/hashimkarim/homebrew-tap/blob/main/Formula/usagestat.rb"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/Homebrew-tap-FBB040.svg?variant=outline&amp;size=sm&amp;logo=homebrew&amp;mode=dark">
    <img alt="Homebrew: hashimkarim/tap/usagestat" src="https://shieldcn.dev/badge/Homebrew-tap-FBB040.svg?variant=outline&amp;size=sm&amp;logo=homebrew&amp;mode=light">
  </picture></a>
  <a href="https://copr.fedorainfracloud.org/coprs/hashimkarim/usagestat/"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/Fedora-COPR-51A2DA.svg?variant=outline&amp;size=sm&amp;logo=fedora&amp;mode=dark">
    <img alt="Fedora COPR: hashimkarim/usagestat" src="https://shieldcn.dev/badge/Fedora-COPR-51A2DA.svg?variant=outline&amp;size=sm&amp;logo=fedora&amp;mode=light">
  </picture></a>
  <a href="https://launchpad.net/~hashimkarim/+archive/ubuntu/usagestat"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/Ubuntu-PPA-E95420.svg?variant=outline&amp;size=sm&amp;logo=ubuntu&amp;mode=dark">
    <img alt="Ubuntu PPA: hashimkarim/usagestat" src="https://shieldcn.dev/badge/Ubuntu-PPA-E95420.svg?variant=outline&amp;size=sm&amp;logo=ubuntu&amp;mode=light">
  </picture></a>
  <a href="LICENSE"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/Hashim-K/usagestat/license.svg?variant=outline&amp;size=sm&amp;mode=dark">
    <img alt="MIT license" src="https://shieldcn.dev/github/Hashim-K/usagestat/license.svg?variant=outline&amp;size=sm&amp;mode=light">
  </picture></a>
</p>

- Probe provider accounts through JavaScript plugins and export JSON or CSV.
- Keep usage available in a local dashboard with an optional background daemon.
- Connect to **T3 Code → Usage → Limits** through the built-in CLIProxyAPI bridge.
- Install both `usagestat` and `usagestatd`, plus bundled provider plugins, from
  your preferred package channel.

## Install

The stable backend is **[v2.5.0](docs/releases/v2.5.0.md)** for Linux
x64/ARM64 (glibc 2.39+), macOS 11+ (Apple Silicon and Intel) and Windows 10+ x64.
macOS and Windows builds are unsigned. Its [publication record](docs/releases/v2.5.0-publication.md)
tracks channels; package feeds can lag the GitHub release. v2.3 adds cost per
repository and git branch, run-out forecasts, `usagestat sessions`, `whatif`,
`top`, `statusline` and `mcp`, opt-in hooks, budgets and multi-machine sync, and
a daemon that restarts itself after upgrades. `/v1/providers`, `/v1/usage` and
optional SDK run ingestion keep their existing contracts.

Desktop bar frontends for Windows and macOS are not included yet.

Separate **[alpha packages and installation instructions](docs/alpha.md#alpha-package-repositories)**
are available through Fedora COPR, the Ubuntu PPA, AUR, Homebrew (including macOS),
Scoop and npm. WinGet has published alpha.3; alpha.4 awaits review of its updated
privacy metadata and manifests. Chocolatey awaits community review.
The linked guide tracks
each channel's actual availability.

<p>
  <a href="https://www.npmjs.com/package/@hashimkarim/usagestat"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/npm-alpha-CB3837.svg?variant=outline&amp;size=sm&amp;logo=npm&amp;mode=dark">
    <img alt="npm alpha package" src="https://shieldcn.dev/badge/npm-alpha-CB3837.svg?variant=outline&amp;size=sm&amp;logo=npm&amp;mode=light">
  </picture></a>
  <a href="https://copr.fedorainfracloud.org/coprs/hashimkarim/usagestat-alpha/"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/Fedora-alpha-51A2DA.svg?variant=outline&amp;size=sm&amp;logo=fedora&amp;mode=dark">
    <img alt="Fedora alpha package" src="https://shieldcn.dev/badge/Fedora-alpha-51A2DA.svg?variant=outline&amp;size=sm&amp;logo=fedora&amp;mode=light">
  </picture></a>
  <a href="https://aur.archlinux.org/packages/usagestat-alpha-bin"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/AUR-alpha-1793D1.svg?variant=outline&amp;size=sm&amp;logo=archlinux&amp;mode=dark">
    <img alt="AUR alpha package" src="https://shieldcn.dev/badge/AUR-alpha-1793D1.svg?variant=outline&amp;size=sm&amp;logo=archlinux&amp;mode=light">
  </picture></a>
  <a href="https://launchpad.net/~hashimkarim/+archive/ubuntu/usagestat-alpha"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/Ubuntu-alpha-E95420.svg?variant=outline&amp;size=sm&amp;logo=ubuntu&amp;mode=dark">
    <img alt="Ubuntu alpha PPA package" src="https://shieldcn.dev/badge/Ubuntu-alpha-E95420.svg?variant=outline&amp;size=sm&amp;logo=ubuntu&amp;mode=light">
  </picture></a>
  <a href="https://github.com/hashimkarim/homebrew-tap/blob/main/Formula/usagestat-alpha.rb"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/Homebrew-alpha-FBB040.svg?variant=outline&amp;size=sm&amp;logo=homebrew&amp;mode=dark">
    <img alt="Homebrew alpha package" src="https://shieldcn.dev/badge/Homebrew-alpha-FBB040.svg?variant=outline&amp;size=sm&amp;logo=homebrew&amp;mode=light">
  </picture></a>
  <a href="https://github.com/hashimkarim/scoop-bucket/blob/main/bucket/usagestat-alpha.json"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/Scoop-alpha-3B82F6.svg?variant=outline&amp;size=sm&amp;logo=windows&amp;mode=dark">
    <img alt="Scoop alpha package" src="https://shieldcn.dev/badge/Scoop-alpha-3B82F6.svg?variant=outline&amp;size=sm&amp;logo=windows&amp;mode=light">
  </picture></a>
</p>

Choose a package manager already available on your system. See the
[v2.5.0 publication record](docs/releases/v2.5.0-publication.md) for current
versions and feed publication status, and [installation](docs/installation.md)
for macOS and Windows steps.

| Channel | Published OS / CPU support | Package |
| --- | --- | --- |
| [npm](https://www.npmjs.com/package/@hashimkarim/usagestat) | Linux glibc 2.39+ x86-64/ARM64, macOS 13.5+ Apple Silicon/Intel, Windows x64; Node 24+ | `@hashimkarim/usagestat@2.5.0` |
| [Homebrew](https://github.com/hashimkarim/homebrew-tap/blob/main/Formula/usagestat.rb) | macOS 11+ Apple Silicon/Intel; Linux glibc 2.39+ x86-64/ARM64 | `hashimkarim/tap/usagestat` |
| [Arch Linux / AUR](https://aur.archlinux.org/packages/usagestat-bin) | Arch Linux · x86-64 | `usagestat-bin` — release binaries |
| [Fedora COPR](https://copr.fedorainfracloud.org/coprs/hashimkarim/usagestat/) | Fedora 43, 44, 45, Rawhide · x86-64 | `usagestat` |
| [Ubuntu PPA](https://launchpad.net/~hashimkarim/+archive/ubuntu/usagestat) | Ubuntu 24.04 LTS (Noble) · amd64 | `usagestat` |
| [GitHub Releases](https://github.com/Hashim-K/usagestat/releases/latest) | Linux glibc 2.39+ x86-64/ARM64, macOS 11+, Windows x64 | `.tar.gz` / `.zip` archives and the Windows per-user installer |

### Arch Linux

With an existing AUR helper:

```bash
yay -S usagestat-bin
```

[Helper-free installation and PKGBUILD review](docs/installation.md#arch-linux--aur).

### Homebrew on Linux

With [Homebrew installed](https://docs.brew.sh/Installation):

```bash
brew install hashimkarim/tap/usagestat
```

The release binaries require **system glibc 2.39+** (for example, Ubuntu 24.04).
For older systems, use a [source build](docs/installation.md#from-source).

If Homebrew asks for trust, review and approve this formula. See the
[formula-scoped trust instructions](docs/installation.md#homebrew-on-linux).

### Fedora

```bash
sudo dnf install dnf5-plugins
sudo dnf copr enable hashimkarim/usagestat
sudo dnf install usagestat
```

### Ubuntu 24.04

```bash
sudo apt update
sudo apt install software-properties-common
sudo add-apt-repository ppa:hashimkarim/usagestat
sudo apt update
sudo apt install usagestat
```

For direct downloads, source builds, upgrades, and removal, see the
[installation guide](docs/installation.md).

## First run

```bash
usagestat --version
usagestat list
usagestat config validate
```

You should see the installed version, discovered providers, and configuration
validation results. Provider access is separate from installation: sign into
its supported CLI/app or configure its credentials before probing. For example:

```bash
usagestat usage claude
usagestat --json usage claude
```

To include a provider in regular polling, add it to
`~/.config/usagestat/config.toml` (or the corresponding XDG config directory):

```toml
[[providers]]
id = "claude"
enabled = true
```

On Linux with a systemd user session, start the dashboard and enable startup at
login:

```bash
usagestat daemon enable
usagestat daemon status
usagestat dashboard
```

The dashboard is at <http://127.0.0.1:6736/dashboard>. Use
`usagestat dashboard --url` to print its link over SSH. Without systemd, run
`usagestatd` in a terminal and open that URL while it is running. CLI probes work
without starting the daemon.

### Connect T3 Code

```bash
usagestat daemon t3 auto
usagestat daemon key
```

With the daemon running, add `http://127.0.0.1:6736` as a CLIProxyAPI hub in T3
Code and paste the printed management key. T3 mode is remembered across daemon
stops and restarts. `usagestat daemon t3 off` disables the bridge;
`usagestat daemon disable` stops the daemon and turns off autostart.
See the [T3 Code setup guide](docs/t3-code.md) for supported quotas and details.

### Usage for one repository

Run `usagestat project` inside a repository to see what Claude Code, Codex,
Gemini CLI and Amp cost there today, over 7 and 30 days, and in total, with the
top models. Subfolders and git worktrees (including T3 and Claude Code agent
worktrees) count toward the main repository. On macOS, folders under Desktop,
Documents, Downloads, iCloud Drive, cloud storage and `/Volumes` keep their own
name instead, because looking for their repository would trigger a privacy
prompt. Pass a directory
(`usagestat project ~/src/app`), `--name` to choose a project explicitly, or
`--json` for structured output. It reads the running daemon.

To cap a repository's spend, add a `[[budgets]]` entry to `config.toml`;
`usagestat project` then shows the month's spend against it, and a hook
subscribed to `budget_threshold` alerts on crossings. See
[budgets](docs/cli.md#budgets).

Add `--branches` to split the cost by git branch, so you can see what a feature
branch cost. Claude Code and Codex record the branch in their logs; Gemini CLI
and Amp do not. In the dashboard, select a row in a provider's Projects tab to
expand it by branch.

### Costliest sessions

`usagestat sessions` lists the agent sessions that cost the most, with the agent,
project, git branch, main model and how long each ran. By default it covers
sessions active in the last 30 days; change that with `--days 7` (or `--days 0`
for all time), limit to one project with `--here` or `--project NAME`, and set
the count with `--limit`. A session's cost is its whole cost, including days
before the window. The dashboard's Sessions tab shows the same ranking per
provider.

### What if another model

`usagestat whatif claude-sonnet-5-5` recosts the last 30 days of local usage at
another model's API rates, per model used, for example
`Total $2370.49 → $1187.69 (-50%)`. It picks the log source matching the
model's vendor; use `--provider`, `--from MODEL` to recost only one model's
usage, and `--days` (0 for all time). It's a rough guide: it applies base rates
to the same token counts, while another model would have used a different number
of tokens.

### Live view

`usagestat top` is a live terminal view: quotas with reset times and run-out
forecasts, today's cost per agent, and sessions active in the last 30 minutes
with their cost per hour. It refreshes every 10 seconds (`--interval`); Ctrl-C
quits. `--once`, or piping the output, prints a single frame.

### MCP server for agents

`usagestat mcp` lets an agent ask about its own usage: quota status and run-out
forecasts, the current repository's cost by agent and branch (with its budget),
the costliest sessions, and model what-ifs. All tools are read-only. Nothing runs
until you add it to an agent; the agent starts it when needed, and it reads the
running daemon.

```bash
claude mcp add usagestat -- usagestat mcp      # Claude Code
```

```toml
# Codex: ~/.codex/config.toml
[mcp_servers.usagestat]
command = "usagestat"
args = ["mcp"]
```

If the agent runs with a different config or data directory than your daemon,
add `--bind 127.0.0.1:6736` so it finds the daemon.

### Agent statuslines

`usagestat statusline` prints one line of quotas, reset times and today's cost
from the running daemon, for example
`Claude · Session 23% (2h54m) · Weekly 39% (42h54m) · today $317.13`.
It never probes providers, so it is cheap to call on every prompt. For Claude
Code, add this to `~/.claude/settings.json`; the session payload on stdin selects
the Claude provider:

```json
{ "statusLine": { "type": "command", "command": "usagestat statusline" } }
```

When a quota window is on track to run out before it resets, the line says so,
for example `Session 72% (2h00m, out in 1h05m)`. The dashboard shows the same
warning under each quota bar.

Name providers to choose them explicitly (`usagestat statusline codex`), add
`--json` for structured output, or `--no-color` to drop the 75%/90% colours.

## Providers and configuration

Plugins are discovered from:

1. `USAGESTAT_PLUGIN_DIR`
2. `~/.config/usagestat/plugins`
3. Installed `share/usagestat/plugins` and `lib/usagestat/plugins` under the binary prefix
4. `./plugins`

The [generated provider inventory](docs/provider-compatibility.md) lists the
current catalog, source modes and validation coverage. Provider-specific setup
fields appear under dashboard **Settings → Collection**. New providers are
opt-in; enable only the accounts you use. See [provider sources](docs/provider-sources.md)
for billing scope, manual sessions and alternate sources.

The released `v2.0.0` and `v2.0.1` packages contain 97 providers. `v2.0.2` adds
three opt-in web providers: Muse (`muse.ai`, separate from Muse Code), LithosAI
and WorkBuddy. These and the 20 providers added in `v2.0.0` are disabled by
default; enable only the ones you use. See the
[provider compatibility reference](docs/provider-compatibility.md) for supported
data sources and validation coverage.

Configure the new providers under dashboard **Settings → Collection**. Each
uses its own saved session cookie header. LithosAI requires both
`__Host-console_session` and `__Host-console_csrf` from the same console session;
the native host attaches the CSRF header only on its permitted console routes.
WorkBuddy also requires the full **Browser User-Agent** from the browser that
supplied the cookies, exposed under its provider-specific settings. Automatic
browser import and WorkBuddy desktop credential decryption are not implemented.
The new paths are covered by synthetic fixtures; live credentials remain
unqualified. TypeSafe's Cloudflare protection remains a limitation, reported
as an unavailable measurement rather than an expired login or zero usage.

OpenCode Go reads the current credential table in a selected OpenCode 2 database
and deduplicates migrated history. After the credential-import migration completes, an empty table means logout;
its imported `auth.json` is not reused. Before that marker exists, `auth.json`
remains authoritative. Set `databasePath` for a preview channel or
additional source to keep credentials and history on that selected database.

`usagestat --json list` includes provider-owned UI metadata. Icon paths are
resolved to absolute SVG paths; `icon.path` is the monochrome/default icon and
`icon.colorPath` is present only when a separate color SVG is available.
Shared artwork comes from `@agenticdriver/provider-icons`, pinned and vendored
under `plugins/_provider-icons`; custom provider icons still take precedence.
Run `node tools/provider-icons.mjs --check` to verify the selected assets.

The daemon also checks the library's latest stable GitHub release a minute
after start and then daily, so new and refreshed logos arrive without an app
update. A release is used only after its archive matches the published SHA-256
and every SVG passes validation (plain vector artwork, no scripts or external
references); it is kept under `provider-icons/` in the data directory with the
previous version, and the bundled copy remains the offline fallback.
`/v1/icon-catalog` reports the active `version` and `source`. Provider IDs whose
mark has another name are mapped in
`crates/usagestat-daemon/src/provider-icon-aliases.json`. Set
`iconUpdates = false` in the config to keep the bundled icons.

<details>
<summary>Configuration paths and advanced example</summary>

Default config path:

```text
~/.config/usagestat/config.toml
```

Default cache path:

```text
~/.local/share/usagestat/snapshots.json
```

An advanced example with separate accounts and sources (`mock` requires the
dev-only plugins described below):

```toml
refreshSec = 60
pluginDirs = ["/path/to/more/plugins"]

[[providers]]
id = "mock"
enabled = true

[[providers]]
id = "claude"
instanceId = "claude-web"
displayName = "Claude Web"
enabled = true
source = "web"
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
```

Both binaries accept overrides:

```bash
cargo run -p usagestat-cli -- --config ./config.toml --plugin-dir ./plugins list
cargo run -p usagestat-daemon -- --config ./config.toml --refresh-sec 30
```

</details>

## Dashboard and history

The dedicated **History** tab is included in v2.0.0. History adds provider/date filters, daily/weekly/monthly
charts, previous-period comparisons, and CSV export of saved daily reports.
Quota-only providers retain their snapshot charts. See
[CLI and dashboard documentation](docs/cli.md).

To see what a subscription is worth, set a provider's **Plan price** in
Settings → Display. Its tab then compares this month's API-equivalent cost with
the price (for example `5.7×`, with the month's projection and the cache
discount), and the Overview adds a combined plan value card.

To add up several machines, point each daemon at a shared folder (Syncthing,
Dropbox, a network drive) in `config.toml`:

```toml
[sync]
dir = "~/Sync/usagestat"
machine = "desktop"   # optional; defaults to the host name
```

Each daemon then writes `<machine>.json` there at most every 10 minutes (daily
cost per project only: no paths, prompts or account details), and the Overview
shows a Machines table with an all-machines total, also at `/v1/machines`.
Without `[sync]` nothing is written.

The dashboard also has Used/Remaining quotas, month-to-date and all-time
history ranges, daily ledger rows, partial/unpriced cost indicators, and portable
display preferences. Saved daily usage is available through JSON cost reports
and `/v1/history/daily/<provider>/<period>` (`month`, `all`, or a day count).
`/metrics` exports provider health and quota gauges for Prometheus without
credential or account labels. See [history accounting](docs/history-accounting.md)
for source precedence, model estimates, cache savings, and pricing coverage.
Model prices come from [`pricing/models.json`](pricing/models.json); the daemon
picks up newly published prices daily without an app update, and a local
`pricing.json` in the config directory can add or correct a rate.

The v2.0.1 dashboard's **Settings** tab separates **Display** preferences from
shared backend **Collection** setup. Display includes visibility, names, ordering,
trackers, provider logo variants, monochrome/colour, themes, thresholds and layout.
Collection configures polling, provider sources and write-only credentials after
unlocking with the private local setup key. Display stays independent of UsageStat
Bar. Charts offer hover, focus and tap details for recorded quotas, tokens and costs.
Upgrade the daemon to v2.0.1 to receive these settings; existing v2.0.0 binaries
and tags are unchanged.
See [dashboard settings](docs/dashboard-settings.md) and
[automatic service updates](docs/installation.md#automatic-updates-on-fedora).

### Usage on another computer

One computer can be a hub that combines the usage of the others and shows it on each of
them, also on a laptop that runs no agents. `usagestat hub pair` prints a code to paste on
the other computer; there is no certificate or proxy to set up. Each Claude and Codex account
shows once and costs are added up. See [remote hub](docs/remote-hub.md).

### Event hooks

The daemon can run a command or POST a JSON webhook when a quota crosses a
threshold or resets, or a provider starts failing or recovers:

```toml
[[hooks]]
events = ["quota_threshold", "provider_failing"]
command = ["notify-send", "usagestat"]
```

Test with `usagestat hooks test quota_threshold`. See
[event hooks](docs/cli.md#event-hooks) for events, payload and limits.

## Development

Build and install a separate dev profile with a current stable Rust toolchain
and the [source-build prerequisites](docs/installation.md#from-source):

```bash
scripts/install-dev.sh
usagestat-dev --version
```

`usagestat-dev daemon enable` uses the separate `usagestat-dev.service` and dev
config/data directories.

This starts from CrossUsage's architecture, but uses separate project names and
contracts:

- `usagestat-core`: shared models, config, paths, cache.
- `usagestat-plugins`: JavaScript provider plugin loader/runtime.
- `usagestat-cli`: scriptable CLI.
- `usagestat-daemon`: local polling daemon with an HTTP API.

<details>
<summary>Run commands directly from the checkout</summary>

```bash
cargo run -p usagestat-cli -- list
cargo run -p usagestat-cli -- --plugin-dir templates/dev-providers --json usage mock
cargo run -p usagestat-cli -- usage --provider claude --save
cargo run -p usagestat-cli -- status claude codex
cargo run -p usagestat-cli -- export --format csv
cargo run -p usagestat-cli -- auth import-cookies --provider codex --format json
cargo run -p usagestat-cli -- config validate
cargo run -p usagestat-cli -- cache clear --history
cargo run -p usagestat-cli -- plugin validate
cargo run -p usagestat-daemon
curl http://127.0.0.1:6736/v1/usage
```

</details>

## HTTP API

Endpoints in the source checkout:

- `GET /health`
- `GET /v1/providers`
- `GET /v1/usage`
- `GET /v1/usage/:providerId`
- `GET /v1/status` ([provider incident status](docs/provider-status.md))
- `GET /v1/local-usage/:source/:report` for `claude`, `codex`, `gemini` or
  `amp` (`daily`, `weekly`, `monthly`, `hourly`, `projects`, `branches`,
  `project-hours`,
  `session`, `blocks`, `models`), and
  `GET /v1/local-usage/:source/whatif?model=…&days=…&from=…`
- `GET /v1/local-usage/:source/recent` (the last month in local days, from memory)
- `GET /metrics` (Prometheus; see the [Grafana dashboard](docs/grafana/README.md))
- `POST /v1/hub/pair`, `GET /v1/hub/snapshot` and `PUT /v1/hub/report` (opt-in, pairing
  required; also on the hub's own HTTPS port 6738; see the [remote hub](docs/remote-hub.md))
- `GET /v0/management/quota-scheduler/status` (opt-in, management key required)

See [CLI documentation](docs/cli.md) for usage/history exports and daemon controls.

<details>
<summary>Plugin host API</summary>

Provider plugins export `globalThis.__usagestat_plugin.probe(ctx)`.

A copyable plugin template lives at `templates/provider-plugin`. It includes
examples for `api`, `oauth`, `local`, `cli`, and `web` source modes. Dev-only
example providers live under `templates/dev-providers` and are not loaded or
packaged as production providers.

Available context:

- `ctx.nowIso`
- `ctx.sourceMode`
- `ctx.app.version`
- `ctx.app.platform`
- `ctx.app.appDataDir`
- `ctx.app.pluginDataDir`
- `ctx.host.log.info|warn|error(message)`
- `ctx.host.env.get(name)` for allowlisted variables
- `ctx.host.fs.homeDir`
- `ctx.host.fs.exists(path)`
- `ctx.host.fs.readText(path)`
- `ctx.host.fs.listDir(path)`
- `ctx.host.http.request({ url, method, headers, bodyText, timeoutMs })`
- `ctx.host.command.run({ program, args, timeoutMs })` for allowlisted commands

Host HTTP responses use:

```json
{
  "status": 200,
  "headers": {},
  "bodyText": "{}"
}
```

</details>

## Documentation and contributing

- [Installation, upgrades, and removal](docs/installation.md)
- [CLI reference and troubleshooting](docs/cli.md)
- [T3 Code integration](docs/t3-code.md)
- [GNOME extension integration](docs/gnome-extension.md)
- [Release publishing and platform maintenance](docs/distribution.md)
- [Provider plugin template](templates/provider-plugin/README.md)
- [Changelog](CHANGELOG.md)

For changes, run `cargo test --locked --workspace`. Report bugs or propose
changes through [GitHub issues](https://github.com/Hashim-K/usagestat/issues).

## License

[MIT](LICENSE). This project builds on CrossUsage's architecture. Adapted provider
code and assets retain their [upstream notices](plugins/UPSTREAM-LICENSES.md).
