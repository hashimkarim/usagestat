# Changelog

## Unreleased

- See the usage of all your computers in one place, also on one that runs no agents. `usagestat hub pair` makes a computer the hub and prints a code; paste it into UsageStat Bar or `usagestat hub join` on another. A Claude or Codex account used on several computers shows once, with its newest limits, and log costs are added up. The hub has its own HTTPS on port 6738, which is closed until you pair a computer and serves nothing else. See `docs/remote-hub.md`.
- Two or more named Claude, Codex, Gemini or Amp sources without a plain one now get their local logs summarized.

## 2.5.0 - 2026-12-19

- The dashboard has a Projects tab: cost for every project across Claude Code, Codex, Gemini CLI and Amp, with a weekly activity strip, the last 7 days and when it was last used. Open a project for its cost by day, by weekday and hour, and by model; choose a day to see it hour by hour. Search, filter by this week, quiet or dormant, and cover 30 days to all time. Days and hours are in the browser's time zone, and amounts are API-rate estimates.
- `GET /v1/local-usage/<source>/project-hours` returns the cost and tokens behind it by UTC hour, project and model.

## 2.4.4 - 2026-12-19

- `usagestat usage` no longer runs ccusage for Claude and Codex, which reread every session log on each call (about 27 GB per refresh with 26 GB of logs) because ccusage reads the whole history whatever `--since` says. The CLI now asks the running daemon for local totals through the new `GET /v1/local-usage/<provider>/recent`. Without a daemon, quotas still show and local totals are left out. A log root the daemon does not summarize still uses ccusage.
- `usagestat cost --json` runs ccusage only for a provider the daemon has never summarized, saves the result, and repeats the scan at most once an hour.

## 2.4.3 - 2026-12-09

- Antigravity is one `antigravity` provider that reads limits only through the official `agy usage --json` (agy 1.5.22 or newer), following Google's updated Antigravity terms, which forbid third-party use of its sign-in tokens. Background refreshes run agy at most once every 5 minutes and reuse that reading in between; a manual refresh always runs it. It shows Gemini 5h and weekly, Argon weekly and Other 5h and weekly limits. The token, Cloud Code and IDE language-server paths are removed, and `antigravity-cli` and `antigravity-ide` settings move to `antigravity` automatically.
- Codex archived sessions compressed as `.jsonl.zst` are read, and a session present both plain and compressed counts once. A symlinked log folder is followed and each file counts once. The local log cache rebuilds once (cache v16).
- Project grouping no longer follows a symlinked or oversized `.git`, and on macOS never reads Desktop, Documents, Downloads, iCloud Drive, CloudStorage or `/Volumes` to find a project.
- CLIProxyAPI maps Codex Pro 100, 200 and 500 plans to Pro Lite, Pro and Pro Max.
- Claude shows a weekly usage breakdown by product, monthly spend without a cap, Ultra for Max 20x, the selected organisation's plan on the web, and honours `CLAUDE_SECURESTORAGE_CONFIG_DIR`.
- Cursor: team usage, credits and bonus spend were shown 100× too high; they now convert cents correctly. Merged billing accounts show credits and On-demand from the new billing APIs, and On-demand prefers reported spend.
- Copilot works with GitHub Enterprise Cloud through `GH_HOST` (github.com or `*.ghe.com`), shows "Copilot subscription ended", and hides a contradictory premium-request snapshot.
- OpenRouter adds Budget, daily Free Requests, UTC reset times and the plan; management keys sum all keys. Ollama adds the plan and Today, Yesterday and Last 30 Days. Perplexity shows credit pools in spending order, including the organisation pool.
- LiteLLM uses the member's team budget. OpenCode Go accepts Console logins and `OPENCODE_API_KEY`. Z.ai shows rate-limit resets and explains an inactive GLM Coding Plan.
- Windsurf, Mistral, Venice, xAI, Grok, Doubao, Kimi, Kiro, Qoder and AWS Bedrock follow their latest APIs: partial data is kept instead of failing, Venice falls back to key rate limits, Kiro lists each bonus grant, Qoder shows a Teams balance, and Bedrock keeps measured $0 days and caches results for 6 hours.
- New provider: Morse (key limit and additional usage).
- Price Claude Fable and Mythos 5, 5.1 and 5.2 at Anthropic's published rates.
- Bundle provider-icons 1.2.1. Lobot, API Store, Qwen Cloud and Morse have their own marks, and TrustedRouter gains a colour icon; Claude Platform, Google Developer, SiliconFlow and Trae CN use the Claude, Google, SiliconCloud and Trae marks with their colour versions; LLM Proxy shows its own chain mark instead of the OpenAI logo. 122 providers now take their icon from the library.
- Colour icons follow the dashboard theme: parts drawn in the theme's ink (`/v1/icons/…?ink=RRGGBB`) no longer turn black on the dark theme (LongCat, Poe, Qoder, Tripo), and Kimi's K no longer disappears on the light theme. A "colour" icon painted in a single neutral ink, such as Morse's, is shown as the monochrome mark.

## 2.4.2 - 2026-11-24

- Codex requests on the Fast or Ultrafast service tier are priced at OpenAI's published rates instead of Standard: Fast 2× on GPT-6 and GPT-6.x (2× or 2.5× on GPT-5.x up to 272K input tokens), Ultrafast 6× on GPT-6 Astra and GPT-6.1 Sol and 3× on GPT-6.2 Astra and Sol until 2027-03-01 08:00 UTC, then 6×. The tier comes from each rollout's thread settings; a turn that sees two tiers stays Standard and subagents do not inherit a parent's tier. Ultrafast on a model without a published rate shows no cost. The local log cache rebuilds once (cache v15).
- Cursor spend falls back to Tokscale's local cache (`~/.config/tokscale/cursor-cache` or `$TOKSCALE_CONFIG_DIR`) when the dashboard query fails, for automatically detected logins only. These days are labelled "Tokscale cache", rank below live billing, and show no cost when any event is incomplete.

## 2.4.1 - 2026-11-24

- Notion reads the personal Standard and Select allowance pools (with credit counts) that workspaces now report, including when the old rate-limit status is `not_applicable`, which previously failed. A Notion Credits balance is shown when available.
- Amp recognises workspaces paid by an enterprise (plan Enterprise, one row per workspace) instead of showing $0.00 credits, and reads `Amp Free: N% remaining today` and per-workspace `$N remaining` balances.
- Grok shows the prepaid balance, and a balance-only account is no longer rejected.
- MiMo can read the Token Plan API with a `tp-` key (`MIMO_API_KEY`, region `cn` or `sgp`); auto mode prefers it over browser cookies.
- OpenAI API sends `OpenAI-Organization` (setting, `OPENAI_ORGANIZATION_ID` or `OPENAI_ORG_ID`) on the legacy credit-grant balance request.
- MuseAI finds its subscription action on deploys that serve `static/immutable/chunks`. Claude Platform lists at most 24 other credit grants.
- New provider: TrustedRouter (API key spend limit and daily, weekly and monthly usage).
- Correct GPT-6 Rosalind prices to OpenAI's published rates: cache writes $12.50 (was $18.75) and long-context requests $20 in / $75 out / $2 cache read / $25 cache write (were 1.5× higher). Saved Rosalind usage reprices once the new catalog arrives.
- Bundle provider-icons 1.1.0 (was 0.1.0-alpha.1), so fresh installs show the current logos before their first icon download. 116 providers take their icon from the library, up from 64.

## 2.4.0 - 2026-11-20

- Quota probes no longer run ccusage. The Codex and Claude plugins read Today, Yesterday, Last 30 Days and Usage Trend from the daemon's background log summary (`ctx.host.localUsage`), in local time. On a machine with 20 GB of Codex logs this cut steady-state CPU from about 0.8 cores to 0.02 and disk reads from about 140 GB to under 1 GB per 10 minutes. ccusage remains for log roots the daemon does not summarize and for `--no-poll` hosts. Partly priced days show their known cost as a lower bound (`$8.32+`).
- Fix Codex double counting: a request ledger record and its `token_count` mirror now pair even when their cumulative counters differ, which counted most requests in recent rollouts twice (30-day totals were about 60% high). Recounts also include archived sessions, which ccusage skips. The local log cache rebuilds once (cache v14).
- The local log cache writes only changed entries to a small delta file instead of rewriting the full snapshot each minute, deduplicates requests once per change, and rewrites saved daily history only when logs change.
- Model prices move to `pricing/models.json`. The daemon downloads the published catalog daily, a local `pricing.json` in the config directory can add or correct rates, and new rates reprice saved usage. Each event is priced at the rate that applied on its day; a price change adds a dated entry, so earlier usage keeps its price. `GET /v1/pricing` shows the active version; `pricingUpdates = false` stops downloads. A daily workflow proposes new prices from LiteLLM, starting with 25 OpenAI models including GPT-6.2 Astra and Sol.
- Provider icons update from AgenticDriver provider-icons releases without an app update: the daemon checks the latest stable release daily, verifies its SHA-256 and every SVG, and keeps the bundled copy as a fallback. Installed apps gain library logos for 117 of 124 providers. SVG replies are sandboxed. `/v1/icon-catalog` shows the active version; `iconUpdates = false` keeps the bundled icons.
- Dashboard settings are split into tabs (Appearance, View, Providers, Details & alerts, Collection) and use the full width. Display settings list only providers that collect or have saved usage; Collection has Collecting, Paused and Polling views with a filter.

See [release notes](docs/releases/v2.4.0.md).

## 2.3.2 - 2026-11-19

- Publish stable macOS (Apple Silicon and Intel) and Windows x64 builds alongside Linux: GitHub archives and the Windows per-user installer, npm platform packages, and the Homebrew formula on macOS. Binaries are unsigned; the daemon and CLI are unchanged from 2.3.1.
- The alpha Homebrew formula now conflicts with the stable one on macOS as well as Linux.
- Wait up to 45 minutes for npm to show a newly published package before failing.

See [release notes](docs/releases/v2.3.2.md).

## 2.3.1 - 2026-11-19

- A managed daemon now restarts itself into an upgraded executable. It checks its installed path once a minute and, after a replacement has settled for 30 seconds and reports a `usagestatd` version, shuts down normally and re-executes in place with the same process, settings and autostart. This works for every package format that replaces the file in place. Upgrading to this version still needs one manual restart; Homebrew needs `usagestat daemon relocate`.
- Remove the RPM post-transaction restart hook (`usagestat-package-sync.service`, `service-sync.py`, `rpm-service-sync.py`) and the RPM's `python3` dependency. On SELinux-enforcing Fedora its root-to-user-session call failed silently, so it never restarted the daemon.

See [release notes](docs/releases/v2.3.1.md).

## 2.3.0 - 2026-11-19

- Add time span and grouping controls to dashboard charts. Usage History plots saved local tokens, cost and cache summed per day, week or month; Cost History, the History page and the activity heatmap gain span controls.
- Align chart axis ticks to calendar periods, adding years where ticks cross one. Mark missing data in line charts with hatched bands and dashed bridges.
- Reprice saved local requests on pricing upgrades without discarding token counters. Add GPT-5 Codex, GPT-5.2 and GPT-5.4 mini rates and Haiku prompt-length tiers. Retained daily rows whose logs are gone fill missing model costs at base rates, labelled `api-rate-aggregate-estimate`.
- Attribute Codex turns whose model is recorded later from that exact turn's metadata; ambiguous turns stay unattributed.
- Add spend alerts: an optional monthly API-equivalent budget and a daily spike alert relative to the 30-day average, shown on the Overview and optionally as browser notifications. The Overview and month-to-date Cost History show a projected month total.
- Add CSV export to Cost History and Usage History, matching each chart's span and grouping. Exported text that a spreadsheet would run as a formula is kept inert.
- Add `usagestat statusline`: one line of quotas, reset times and today's cost from the running daemon, for Claude Code and other agent statuslines.
- Add Projects and Hours panels to provider tabs: cost per project, and usage by hour of day and weekday in local time. The local log cache now keeps hourly detail (cache v10, rebuilt once from logs).
- Add Gemini CLI and Amp local log sources for token and cost history, alongside Claude Code and Codex. Gemini models stay unpriced until rates are verified. Startup at login keeps `GEMINI_DATA_DIR`, `GEMINI_CLI_HOME` and `AMP_DATA_DIR`.
- Add event hooks: `[[hooks]]` in `config.toml` runs a command or sends a webhook POST when a quota crosses a threshold, resets, or a provider starts failing or recovers. `usagestat hooks test <event>` sends a sample payload. See [docs/cli.md](docs/cli.md#event-hooks).
- Show live provider incidents from Statuspage.io status pages (Claude, OpenAI/Codex, Copilot, Droid, Augment, Deepgram, ElevenLabs, ZoomMate) as badges on cards and provider tabs, via the new `/v1/status` route. Checks run every 5 minutes without credentials; `USAGESTAT_STATUS_CHECKS=0` turns them off. See [docs/provider-status.md](docs/provider-status.md).
- Add a provisioning-ready Grafana dashboard for `/metrics` in [docs/grafana](docs/grafana/README.md).
- Add `usagestat project`: local agent cost and tokens for the repository you're in, per agent and in total. Projects now resolve live subfolders and linked git worktrees to their main repository (cache v12, rebuilt once).
- Add optional multi-machine totals: with `[sync] dir = …`, each daemon publishes daily cost per project to a shared folder and the Overview (and `/v1/machines`) shows every machine and the total.
- Add `usagestat top`, a live terminal view of quotas, today's cost and active sessions. Session reports accept `order=recent`.
- Add `usagestat mcp`, an opt-in MCP server on stdio with read-only tools for quota status, repository cost, costliest sessions and model what-ifs. It runs only when an agent starts it.
- Add optional `[[budgets]]`: monthly API-equivalent limits per project or overall, shown by `usagestat project` and alerted through the new `budget_threshold` hook event. The daemon only reads logs for budgets when a hook subscribes.
- Add `usagestat whatif <model>` and `/v1/local-usage/<provider>/whatif`: recost local usage at another model's base API rates.
- Add `usagestat sessions`: the costliest agent sessions across Claude Code, Codex, Gemini CLI and Amp, filterable by days and project. Session reports gain first activity and branch; the Sessions tab shows branch, main model and duration.
- Add plan value: set a provider's monthly plan price in display settings to compare it with this month's API-equivalent cost, projection and cache savings, per provider and on the Overview.
- Add run-out forecasts: when a quota window is on track to run out before its reset at the current rate, quota bars and `usagestat statusline` say when. A new `quota_forecast` hook event alerts once per window.
- Add cost per git branch: `usagestat project --branches`, a `branches` local usage report, and expandable project rows in the Projects tab. Claude Code and Codex record the branch (cache v13, rebuilt once).
- Projects from agent worktrees (T3 `~/.t3/worktrees/<repo>/t3-…`, Claude Code `<repo>/.claude/worktrees/…`, Codex `~/.codex/worktrees/<id>/<repo>`) are labelled with their repository (cache v11, rebuilt once).
- Add optional combined overview cards for several accounts of the same provider, and an Image button that saves a local PNG summary.
- Collection settings saves now edit `config.toml` in place, keeping key order and comments.
- Fix the systemd unit's `EnvironmentFile=` line, which was quoted and so ignored `daemon.env`. Re-running `daemon enable` repairs existing units.
- Rebrand the dashboard as usagestat. Tooltip explanations appear only in pinned details. Collection settings explain when the backend runs without polling or on a non-local address.

See [release notes](docs/releases/v2.3.0.md).

## 2.2.0 - 2026-11-15

- Add GPT-6.1 Sol API-equivalent cost estimates, including cached input, cache writes and long-context rates. Saved local transcripts are reparsed for the new pricing; retained billing charges remain authoritative.
- Add opt-in SiliconFlow, Tripo, OpenDesign and Google Developer providers (124 total). Update Helmcode, TypeSafe, MuseAI, Trae and WorkBuddy readbacks from reviewed upstream sources.
- Improve Cursor encrypted-token handling and read-only stable CLI fallback, Perplexity manual-session readback, Codex monthly windows, Kimi monthly breakdowns, OpenCode credentials and Synthetic weekly plans. JetBrains gains modern quota parsing and optional bounded local observations.

See [release notes](docs/releases/v2.2.0.md) and the [publication record](docs/releases/v2.2.0-publication.md).

## 2.1.0 - 2026-10-26

- Add 20 opt-in providers (120 total): Abliteration, Aerostack, Chatbox, Claude Platform, Cosmic, Exa, Fal, Flora, FutureAGI, Langdock, Linkup, Munito, Parallel, Sail Research, Sofya, Soniox, Tavily, TinyAPI, Trae CN and X API. Vercel personal budgets and QwenCloud Team Token Plan become explicit alternative sources.
- Correct quota and accounting for OpenCode Go credential migration, Claude reset grants and cloud credits, Cursor unified weekly pools and native billing events, Antigravity merged hosts and Argon weekly pool, Ollama balances, Kimi ratio pools and xAI invoice previews.
- Carry upstream transport and parsing fixes for existing bundled definitions, including Helmcode routing, Hyper source labels and WorkBuddy billing cycles.

See [release notes](docs/releases/v2.1.0.md) and the [publication record](docs/releases/v2.1.0-publication.md).

## 2.0.2 - 2026-10-04

- Adopt Antigravity's Hub request identity, keeping permission denial distinct from expired authentication.
- Read Codex `token_usage_record` request ledgers with thread/session ownership, explicit child-history boundaries, replay and legacy-mirror deduplication. Retain identity through private cache reloads and migrate older cache summaries.
- Support OpenCode 2 current credentials and logout semantics, assistant/completed-compaction history, and migrated message deduplication in explicitly selected databases.
- Prefer Cursor Teams model pools over legacy dollar meters and omit unknown combined usage. Preserve dollar readback when zero pool fields are placeholders.
- Update Muse Code browser fallback to bind blank-email sessions through matching team membership.
- Add opt-in Muse (`muse.ai`), LithosAI and WorkBuddy web providers with provider-owned icons. Keep prepaid balances, weekly quotas, top-ups and spend distinct; bound action discovery and scope cookie/CSRF injection to declared provider routes.
- Expose provider-specific setup requirements in dashboard Collection settings, including WorkBuddy's cookie-owning Browser User-Agent. Live sessions remain unqualified; TypeSafe Cloudflare protection remains explicit.

See [release notes](docs/releases/v2.0.2.md) and the [publication record](docs/releases/v2.0.2-publication.md) for qualification and channel availability.

## 2.0.1 - 2026-09-30

- Add independent dashboard Display settings for provider visibility, ordering, names, trackers, layout, themes, thresholds and notifications. Choose only a provider's own related logo variants, with separate monochrome/colour controls and optional uploaded logos.
- Add local dashboard Collection setup for provider sources, write-only credentials, polling and explicit account instances. Private setup-file proof and a per-launch session protect the loopback-only configuration API; saved changes reload without restarting the daemon.
- Add hover, keyboard-focus and tap details throughout quota, history, token and cost charts, preserving missing, stale and failed observations and separating API-equivalent costs from subscription charges.
- Improve upload buttons, checkboxes, keyboard focus and responsive settings layouts.
- Distinguish Antigravity quota/license denial from expired authentication, retaining explicit unavailable states.
- Ship stable COPR feed configuration, an optional daily RPM update timer and a package transaction hook that refreshes already-running RPM-owned services while preserving their configuration and enablement.
- Preserve the native `/v1` readback and `agenticdriver.usage.v2` ingestion contracts, account bindings, credential scopes and shared provider-icons pin.

See [release notes](docs/releases/v2.0.1.md) and the [publication record](docs/releases/v2.0.1-publication.md) for qualification and channel availability.

## 2.0.0-alpha.4 - 2026-09-28

- Bundle 97 providers with 20 new opt-in integrations, updated quota and account handling, and shared provider icons with their license notices.
- Refresh the dashboard with cost and token breakdowns, cache savings, model history, source comparisons, smooth quota charts, stacked cost charts, and responsive views.
- Persist daily model usage with pricing and source provenance; prefer billing, then deduplicated local transcripts, then ccusage. Keep missing prices and partial data explicit.
- Cache local usage scans and serve compact, bounded history responses to keep large histories responsive.
- Add standalone Claude quota observations and a bounded no-prompt CLI fallback that respects account isolation and throttling.
- Fix Antigravity access-token selection, refresh, account-specific caches, and personal-account quota fallback.
- Preserve actionable credential states in native JavaScript errors and reject local reports for missing explicitly selected profiles.
- Add Prometheus health/quota metrics and update the T3 hub adapter for current cached-usage contracts.
- Build the daemon before HTTP integration tests and verify provider inventories and shared icons before release packaging.

See [release notes](docs/releases/v2.0.0-alpha.4.md) for downloads and qualification limits.

## 2.0.0-alpha.1 - 2026-09-07

- Introduce the Windows/macOS backend alpha with native archives, per-user services, portable paths, credential/helper adapters, provider discovery and capability diagnostics.
- Add transactional Windows installation and retained-version daemon relocation, including native rollback, interrupted recovery and external-lock fixtures.
- Stage and test native npm packages on Linux, macOS and Windows; public npm publication remains pending.
- Keep this unsigned alpha on GitHub Releases while desktop/account/minimum-OS/bar/signing qualification remains open. See [alpha installation](docs/alpha.md) and [release notes](docs/releases/v2.0.0-alpha.1.md).

- Add provider plugin entries for Abacus AI, Alibaba, Alibaba Token Plan, AWS Bedrock, Azure OpenAI, Command Code, Deepgram, Droid, ElevenLabs, Grok, GroqCloud, LLM Proxy, Manus, Moonshot, OpenCode, StepFun, T3 Chat, Vertex AI, and Xiaomi MiMo.
- Back `usagestat cost` and Codex/Claude cost rows with pinned ccusage runners, including total-token columns and 30-day cost summaries.
- Add a local beta workflow: `scripts/install-dev.sh` installs `usagestat-dev` and synced dev plugins under `~/.local`.
- Harden ccusage runner discovery and cleanup by resolving NVM default aliases and killing Unix child process groups on timeout.
- Move provider icon and link metadata into plugin manifests/list output, with absolute monochrome SVG paths and separate color SVG paths where available.
- Add T3 Chat web probing with configured cookie/cURL-header support for Vercel-protected sessions.
- Include T3 Chat full-cURL fallback instructions in cookie-import results.

## 1.0.2 - 2026-05-18

- Add `usagestat test https` to smoke-test the same HTTPS path used by provider plugins.
- Install provider plugins in distro packages and release tarballs.
- Discover installed provider plugins from the binary install prefix.
- Move dev-only providers (`mock`, `host-smoke`) out of the production plugin bundle.
- Add a copyable custom provider plugin template.

## 1.0.1 - 2026-05-18

- Fix HTTPS provider probes by installing the rustls ring crypto provider before plugin HTTP requests.

## 1.0.0 - 2026-05-17

- Initial UsageStat release.
- Publish Linux release binaries and tarballs.
- Add package metadata for COPR, AUR, Homebrew, and Launchpad PPA.
