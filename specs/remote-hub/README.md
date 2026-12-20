# Remote hub

See the usage of all your computers on each of them.

```text
 backend peer ──┐ sends its usage, views everyone's
 backend peer ──┤
                ▼
               hub   combines usage; collecting its own is optional
                ▲
 bar peer ──────┘ only views; needs no CLI, daemon or logins
```

- A **hub** is a usagestat backend that combines usage. It can also collect its own,
  like a desktop, or not, like a small server that only combines.
- A **peer** joins with a pairing code: a backend, or a bar on a computer without one.
- Linked hubs (slice 10) share their computers' reports, for networks whose
  computers cannot reach each other.

[contract.md](contract.md) owns every wire format and rule.
[fixtures/snapshot.json](fixtures/snapshot.json) is an example response that
lets the bar be built before the hub exists.

## Next Agent Prompt

Status, 2026-12-20. Slices 1 to 5 are built with hand-copied tokens and an HTTPS proxy;
slice 3 is on branch `t3/implement-remote-hub-bar` of `usagestat-bar`. None of it is
released or pushed. The user then approved pairing and the plan in slices 7 to 10.
The contract already describes slice 7, so the code is behind it until that is built.

Pairing **replaces** the token commands and the address and token fields. Nothing was
released, so there is nothing to migrate. Release only after slice 7, so that nobody
learns the old setup. Releases still need the user's approval.

Not checked yet: third-party panels, two real computers, a real tailnet, macOS and
Windows, and the one-hour disk comparison of slice 4 against a real log folder.
Update this section before ending your pass.

- [x] [1. Account identity](slices/01-account-identity.md) (usagestat)
- [x] [2. Hub read API](slices/02-hub-read-api.md) (usagestat)
- [ ] [3. Bar hub mode](slices/03-bar-hub-mode.md) (usagestat-bar): completes scenario 1
- [x] [4. Machine reports](slices/04-machine-reports.md) (usagestat)
- [x] [5. Combining machines](slices/05-combining-machines.md) (usagestat): completes scenario 2
- [ ] [7. Pairing, own HTTPS and permanent IDs](slices/07-pairing.md) (both)
- [ ] [8. Peers that send and view](slices/08-peers.md) (both)
- [ ] [9. Hub only, Docker and setup](slices/09-hub-only.md) (usagestat)
- [ ] [10. Linked hubs](slices/10-linked-hubs.md) (usagestat)
- [ ] [6. Setup guide and release](slices/06-setup-and-release.md) (both): after 7, then again for what follows

7 → 8 → 9 → 10. Permanent IDs come first because entry keys contain them, and
changing keys after a release would reset pins.

## The case that must work

Ten computers on three networks, two hubs, and Tailscale only on the hubs and one laptop:

```text
5 office computers → Hub A ⇄ Tailscale ⇄ Hub B ← 4 home computers
                          ↖             ↗
                           master laptop    office, home, or a cafe
```

| The laptop is | Reaches A over | Reaches B over |
|---|---|---|
| at the office | the office network | Tailscale |
| at home | Tailscale | the home network |
| in a cafe | Tailscale | Tailscale |
| offline | – | – (its own usage, and the last combined view marked old) |

Accepted when both hubs list the same ten computers with the same totals, the laptop counts
once, and moving between networks needs no action. The whole case needs slice 10. Slice 7
must already let one peer follow its hub across networks.

## Why it has this shape

- **A separate `/v1/hub/` namespace.** The existing read routes have no login
  and allow cross-origin reads. Adding a token to them would break the
  dashboard and local clients, and exposing them would leak usage. A proxy
  publishes only `/v1/hub/`, as `docs/run-ingestion.md` already does for
  `/v1/run-usage`.
- **One document per refresh.** The bar currently starts a process for each
  provider and cost query. Over a network, one response is faster and cannot mix
  two moments in time.
- **Peers connect out.** Only the hub has an open port; peers may be behind NAT.
- **One pasted code.** It carries the addresses, a one-time secret and the hub's
  certificate, so the user types no address and copies no long-lived token. T3 Code's
  `t3 pair` and Headscale's join keys work alike.
- **The hub brings its own HTTPS.** A home network has no public certificate. Pinning the
  hub's own is as safe and needs no domain, proxy or authority.
- **The hub never receives credentials.** Reports carry readings, not logins.
- **The hub combines, the bar displays.** Every desktop port then shows the
  same numbers.

Rejected after the debate: combining billing between machines (nothing shows which
account a bill covers, and several real cases gave wrong totals), keeping history per
installation (a reinstall would count twice), hub icons and remote refresh (the bar
has icons, and a read token should not start provider commands).

Rejected with pairing: plain HTTP on a home network, as T3 Code allows (anyone on a cafe or
office network could copy a token); a relay or tunnel service like T3 Connect (it exists to
reach a live computer, while usage is small and can wait on a hub, so a hub on a small server
does the same job without accounts); hubs that pass on combined totals (they count twice and
loop; linked hubs share reports instead).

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
- `/v1/hub/` always requires a token, or a one-time code to pair, and sends no CORS
  headers. The hub's network listener serves nothing else.
- The hub's port is closed until the first `usagestat hub pair`.
- A hub never replaces its certificate or ID by itself.
- Existing routes, `[sync]`, the dashboard and local bar mode do not change.
- The bar in hub mode never runs the CLI and never reads or writes the local
  `usagestat` config.
- No compatibility shims: there is no earlier hub version.

## Not included

Remote dashboard or settings, editing provider logins from the laptop, push
notifications from the hub, usage split by project, a hub hosted for others, several people on
one hub (everyone who can view sees everything), and tokens of local models.

## Known limits

- Local logs do not say which account was used, so costs belong to a provider on
  a machine, not an account. The bar already works this way.
- Two machines that read the same log folder (NFS, Syncthing) count it twice.
  Totals alone cannot reveal this, so the setup guide must warn about it.
- If a hub's only known address changes, for example by DHCP, its peers lose it. Pairing
  again keeps all settings. Tailscale or a fixed address avoids it.
- A firewall on the hub can block its port. The hub cannot see this itself, so the peer's
  error names the addresses and port it tried.
- Providers without a stable account ID show one entry per machine.
- A hashed account ID is a pseudonym, not anonymous. Only the user's own hub
  receives it.

## Decisions confirmed by the user


1. HTTPS is mandatory except on loopback, even inside a private network. The hub provides
   it itself (changed 2026-12-20; a proxy did before). A proxy stays possible.
2. Agent machines report every 5 minutes, and a reading is stale after 20.
3. The bar keeps its token in a private file. Sway, i3 and similar sessions often
   have no keyring, and provider keys already live in a local config file.
4. Providers are chosen on the hub. The laptop can only hide entries.
5. Computers join with a pairing code, and a hub may be self-hosted anywhere (2026-12-20).
6. A hub need not collect usage itself (2026-12-20).
7. Hubs on separate private networks can be linked, and one laptop may join several
   hubs (2026-12-20).
