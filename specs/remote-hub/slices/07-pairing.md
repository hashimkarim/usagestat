# 7. Pairing, own HTTPS and permanent IDs

**Unlocks:** joining a hub takes one command, one paste and no other setup.

```text
hub $ usagestat hub pair
Paste this on the other computer within 10 minutes. It works once.

usagestat-pair:eyJ2Ijox…
```

On the other computer: UsageStat Bar, Source, A hub, paste, Pair. Or:

```text
$ usagestat hub join
Pairing code: ▮
Joined desktop as laptop.
```

**Replaces** `hub token …`, `hub connect` and `hub disconnect`, and in the bar the address
and token fields. Remove them; nothing was released.

## Daemon and CLI

| Command | Does |
|---|---|
| `hub pair [--name N] [--view-only] [--address URL]…` | Create the certificate and ID if missing, save a code, wait until the daemon answers on the hub port with that certificate, then print. `--address` adds an address for good, see the contract |
| `hub join` | Read the code from standard input, pair, save, wait for the first report as `connect` does now |
| `hub list`, `hub remove <name>` | Peers with access and date; withdraw one and delete what it reported |
| `hub status` | On a hub: addresses, peers, any problem with the listener. On a peer: as now, with the address in use |
| `hub leave` | As `disconnect` now |

Without a running daemon `pair` says so and prints no code.

- **Who writes the client file.** The daemon now adds peers too. Both it and the CLI take the
  existing file lock, read the file again, change it and write it. The daemon never writes
  from memory, so it still cannot bring back a removed peer. Pending codes live in the same file.
- **Listener.** Its own thread, with its own connection limit, so strangers cannot use up
  the dashboard's. A total deadline covers the handshake and request, not only each read.
  Give it a router that knows only `/v1/hub/`; do not filter the main one.
- **TLS.** `rustls` is already used. `rcgen` (or the smallest alternative) is new in
  `Cargo.lock`. The client's pin check compares the certificate **and** must still call the
  provider's signature verification. Returning "valid" there would let anyone who
  copied the public certificate pose as the hub.
- **Addresses.** Connecting a UDP socket sends nothing and shows which local address a route
  uses. Do it towards a public address, and towards `100.100.100.100` for Tailscale (accept
  only `100.64.0.0/10`). No interface listing, so Docker's bridges never appear.
- **Config.** Optional `[hub]` in `config.toml`: `listen` (default `0.0.0.0:6738`, or `off` for
  proxy-only) and `addresses`, which `--address` also writes to. A malformed table closes
  the port with a reason; it never falls back to the default.
- `HUB_MACHINE` and the reserved name go. The hub's own record uses its ID.

## Bar

- One field for the code and one button. After pairing: the hub's name, when it was last
  reached and over which address, and **Forget**.
- Connections are a list in a private file keyed by `hub.id`, though slice 7 uses one.
  `hub-url` goes away. Pins and hidden entries stay under the entry key.
- The pin must be checked even if the system trusts the certificate. GLib asks only about
  certificates it would reject, so cover that case with a test.
- The bar works without GTK where settings are not GTK, so its companion can pair too.

**Verify:**
- The fixture's code decodes to its content on both sides, and the bar's request is accepted
  by a real daemon with temporary data.
- A used, expired, unknown and malformed code give their own messages. Two peers racing for one
  code: exactly one wins. A repeat after a lost answer succeeds.
- Wrong certificate: refused before the request is sent, also when it is in the system's
  trust store. Right certificate with a signature by another key: refused.
- From another computer, `/v1/usage`, `/dashboard`, `/v1/settings` and `/health` on port 6738 are 404.
- The port is closed before the first code, after it expires unused, and after the last peer goes.
- With Docker running, a code lists no bridge address.
- First address dead, second alive: the peer connects within 5 seconds and remembers it.
- Removing a peer while the daemon runs holds across a pairing at the same moment.
- The certificate and ID survive an upgrade and restart; a damaged file closes the port with a reason.
- The secret, token and code appear in no log, argument or error.

**Delegated:** file layout, the PEM or JSON form of the hub's identity, wording.
