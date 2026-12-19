# Remote hub

Show usage on a computer that has no agents, logins, CLI or daemon of its own.

```text
 agent machine ──┐  PUT /v1/hub/report (report token, outbound HTTPS only)
 agent machine ──┤
                 ▼
               hub  usagestatd on loopback, HTTPS proxy in front
                 ▲
                 │  GET /v1/hub/snapshot (read token)
              laptop  usagestat-bar only
```

Scenario 1 is laptop → hub, where the hub holds the logins. Scenario 2 adds
agent machines that report their own usage, which the hub combines. The laptop
reads the same document in both, so the bar is built once.

[contract.md](contract.md) owns every wire format and rule.
[fixtures/snapshot.json](fixtures/snapshot.json) is an example response that
lets the bar be built before the hub exists.

## Next Agent Prompt

Status, 2026-12-19: specified and revised after a debate between two reviewers
(GPT-6.3 Astra and Gemini Neon). The user approved implementation, with the
decisions below, on the same day. Slices 1, 2, 4 and 5 are built, and
the guide of slice 6 is written (`docs/remote-hub.md`). Slice 3 is committed
locally in `usagestat-bar`, on branch `t3/implement-remote-hub-bar` at `085c68e`; its
agent reports its tests passing, and they have not been run again from here.

Still to do: the bar in a third-party panel and on a second computer over HTTPS, the one-hour disk comparison of slice 4 against a real log folder, the
Tailscale example on a real tailnet (the Caddy one was run in a container), and the
releases, which need the user's approval.
Update this section before ending your pass.

- [x] [1. Account identity](slices/01-account-identity.md) (usagestat)
- [x] [2. Hub read API](slices/02-hub-read-api.md) (usagestat)
- [ ] [3. Bar hub mode](slices/03-bar-hub-mode.md) (usagestat-bar): completes scenario 1
- [x] [4. Machine reports](slices/04-machine-reports.md) (usagestat)
- [x] [5. Combining machines](slices/05-combining-machines.md) (usagestat): completes scenario 2
- [ ] [6. Setup guide and release](slices/06-setup-and-release.md) (both)

1 → 2 → 4 → 5 → 6. Slice 3 needs the contract to build and slice 2 to accept.
Identity comes first because it fixes the entry keys under which the bar saves
pins and thresholds; changing keys later would reset them.

## Why it has this shape

- **A separate `/v1/hub/` namespace.** The existing read routes have no login
  and allow cross-origin reads. Adding a token to them would break the
  dashboard and local clients, and exposing them would leak usage. A proxy
  publishes only `/v1/hub/`, as `docs/run-ingestion.md` already does for
  `/v1/run-usage`.
- **One document per refresh.** The bar currently starts a process for each
  provider and cost query. Over a network, one response is faster and cannot mix
  two moments in time.
- **Agent machines push.** They need no open port and may be behind NAT.
- **The hub never receives credentials.** Reports carry readings, not logins.
- **The hub combines, the bar displays.** Every desktop port then shows the
  same numbers.

Rejected after the debate: combining billing between machines (nothing shows which
account a bill covers, and several real cases gave wrong totals), keeping history per
installation (a reinstall would count twice), hub icons and remote refresh (the bar
has icons, and a read token should not start provider commands).

Rejected earlier: exposing the whole daemon behind a token (too much surface); extending
`[sync]` shared folders (they carry project costs, not limits, and need a sync
tool everywhere); the T3 CLIProxyAPI bridge (a T3-shaped format without costs);
an SSH wrapper around the CLI (a fine stopgap, but needs keys and a remote probe
for each provider).

## Rules that hold across slices

- Limits and billing are never added together. Estimates from local logs are.
- Two readings are the same account only if both carry the same `accountKey`.
  The hub never guesses from names, plans or similar percentages.
- Raw account IDs used as identity, credentials, paths, prompts, session IDs and
  local project names never enter a report. Text a provider plugin displays does,
  and can contain an account email or cloud project name.
- `/v1/hub/` always requires a token, sends no CORS headers, and serves only from
  a loopback listener.
- Existing routes, `[sync]`, the dashboard and local bar mode do not change.
- The bar in hub mode never runs the CLI and never reads or writes the local
  `usagestat` config.
- No compatibility shims: there is no earlier hub version.

## Not included

Remote dashboard or settings, editing provider logins from the laptop, showing
local and hub usage together, several hubs, hub-to-hub relaying, push
notifications from the hub, and usage split by project.

## Known limits

- Local logs do not say which account was used, so costs belong to a provider on
  a machine, not an account. The bar already works this way.
- Two machines that read the same log folder (NFS, Syncthing) count it twice.
  Totals alone cannot reveal this, so the setup guide must warn about it.
- Providers without a stable account ID show one entry per machine.
- A hashed account ID is a pseudonym, not anonymous. Only the user's own hub
  receives it.

## Decisions confirmed by the user


1. HTTPS is mandatory except on loopback, even inside a private network.
   Tailscale Serve, Caddy or similar provides it.
2. Agent machines report every 5 minutes, and a reading is stale after 20.
3. The bar keeps its token in a private file. Sway, i3 and similar sessions often
   have no keyring, and provider keys already live in a local config file.
4. Providers are chosen on the hub. The laptop can only hide entries.
