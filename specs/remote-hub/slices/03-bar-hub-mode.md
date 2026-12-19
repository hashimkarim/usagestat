# 3. Bar hub mode (usagestat-bar)

**Unlocks:** scenario 1 for the user. Scenario 2 needs no further bar work.

**Seam:** a data source that returns the manifests, entries and snapshots the bar
already renders. `cli.js` is the local source; a new hub source sits beside it.
`extension.js` and `platforms/linux/model.js` each have their own refresh loop
today, and both must use the same selected source. Rendering code stays unaware
of where data came from.

**Settings**
- `usage-source`: `local` (default) or `hub`.
- `hub-url`: validated by the contract's transport rules.
- `hub-hidden-entries`: entry keys hidden on this computer.
- The token lives in `usagestat-bar/hub-token` under the user's config directory
  (`XDG_CONFIG_HOME`), mode 0600, together with the address it belongs to. A changed
  address needs a new token, so one is never sent to another server. It never enters GSettings, process arguments, logs, error text or screenshots.

**Behaviour**
- Each refresh makes one snapshot request at the existing refresh interval, with
  a 15 s timeout and an 8 MiB limit. Use Soup 3, as `providerIconUpdates.js` does.
- Hub mode does not look for the CLI, start a CLI or provider command, or call `loadConfig`,
  which would create a local config file. The desktop ports still run the bar's own
  companion process. Custom command providers stay a local
  feature.
- A clean install must be able to choose hub mode before anything creates a local
  config file.
- Entries take the hub's order. `key` fills the role of `providerKey` for pins,
  thresholds and window choices; `providerId` fills `providerBaseId`.
- Pass `snapshot` through `normalizeBackendSnapshot` and the provider's `costs`
  value through `normalizeCostSummary`. That function picks Today and Yesterday by
  local date; hub mode must use the UTC date. Mark amounts with `costKnown: false` as
  incomplete. An uncertain zero is shown, not hidden as if there were no data.
- Show every text line the hub sends. The filter that drops Today and Last N Days
  lines by label is for local mode.
- Identify limit windows by `id`, not by position, so a window that disappears
  after a reset does not shift the others. Drop expired windows while offline too.
- Manual refresh reads the snapshot again and is labelled "Refresh from hub". It
  does not make the hub or agents probe.
- Icons are the bar's own, with the generic icon for an unknown provider.
- Classify errors by `snapshot.state`, not by `source` or badge colour.
- Dashboard and status links open only over HTTPS. The local dashboard action is
  hidden.

**States**

| Situation | Shown |
|---|---|
| Not set up | Prompt to enter the hub address and token |
| Hub unreachable | Last data, marked with its age, and "Hub unreachable" |
| 401 or 403 | "Hub rejected the token", with the role problem named |
| `hub_disabled` | "This server has no hub set up" |
| Other 404, other status, or not JSON | "No usagestat hub at this address", with the HTTP status |
| Unknown schema | Which side to update |
| 502, 503 or 504 | As unreachable; retry at the next interval |
| Entry `stale` | Dimmed, with the age of the reading |
| No entries | "The hub has no providers enabled" |

Pins, thresholds and window choices are saved by entry key in the same settings
as local mode. Switching source must not delete or rewrite the other mode's
choices; unknown keys are ignored. How to store that is the bar's decision.

A failure never falls back to the local CLI and never clears good data. Threshold
notifications do not fire from stale readings or on the first load after
switching source.

**Preferences:** source choice, address, token field, **Test connection** (shows
hub name, version, machines and entry count), and show/hide per entry. GNOME runs
preferences in a separate process, so it needs its own source of entries, such as a
small non-secret cache, and the bar must notice a changed token at once. Pages for
provider logins, CLI path and plugin folder are hidden in hub mode.

**Verify:**
- Contract tests read `fixtures/snapshot.json` through a local test server and
  cover every state in the table.
- With no `usagestat` installed and an empty home, hub mode shows data, runs no
  CLI or provider command and leaves `~/.config/usagestat` absent.
- Redirects, plain HTTP to another host and bad certificates are refused, and the
  token is absent from the failure output.
- Cost tests set the current time, so the fixture's 18 and 19 December rows are
  Yesterday and Today, and include a time zone where the local date differs.
- The two Claude entries in the fixture keep separate pins and limits.
- Switching source cancels running requests, does not mix entries, and restores
  each mode's pins when switched back.
- Existing local-mode contract tests pass unchanged.
- Run GNOME and one GJS panel port for real. Check preferences and the popup in
  light and dark with the `screenshot-critique` skill, and compare the popup with
  local mode using `compare-screenshots`; only the state labels should differ.

**Delegated:** file names, widget layout and wording within the table's meaning.

**Review checkpoint (not blocking):** open the preferences and offline
screenshots for the user, wait about 5 minutes, then decide, record why and
continue.

**Splitting:** this is the widest slice. `usagestat-bar` should cut it into its own
smaller slices under its `specs/`, linking to the contract instead of copying it.
Its draft is `specs/remote-hub/README.md` in that repository.

**Not here:** Windows and macOS ports (bar issues #14 and #15) adopt the same
contract when they exist.
