# Remote hub

See the usage of all your computers in one place, also on one that runs no agents.
One computer is the **hub**. The others join it with a pairing code.

```text
computer with agents ── sends its usage ──▶ hub ◀── views ── laptop (UsageStat Bar only)
```

The [contract](../specs/remote-hub/contract.md) has the exact formats and rules.

## Pair a computer

On the hub, with the daemon running (`usagestat daemon enable`):

```sh
usagestat hub pair
```

It prints a code that works once, for 10 minutes. Treat it like a password until then.
On the other computer, either:

- paste it into UsageStat Bar, with a hub as the source. The computer needs no
  `usagestat`, daemon or logins;
- or run `usagestat hub join` and paste it there. The daemon then sends this
  computer's usage every five minutes, and retries while the hub is away.

Run `hub pair` again for each computer. `--name office` chooses what the hub calls it,
and `--view-only` keeps it from sending usage.

Only the hub needs an open port. It should be a computer that is usually on. Choose its
providers there as usual; other computers can only hide them. A computer that tracks no
usage itself can be a hub too.

## How the connection is protected

The hub has its own HTTPS on port 6738. The pairing code contains the hub's certificate
fingerprint, so a paired computer talks only to that hub. It needs no domain, public
certificate or proxy.

- The port is closed until the first `hub pair`, and again once no computer is paired
  and no code is waiting.
- Nothing but the hub is behind it: no dashboard, settings or other usage routes.
- Each computer has its own key, which you can withdraw.

The certificate is kept in `hub-certificate.json` in the configuration folder (on Windows,
the data folder). Without it, every computer must pair again, so include it in backups.

## Reaching the hub from elsewhere

A code contains the hub's address in its network and, if it has one, its
[Tailscale](https://tailscale.com) address. Paired computers use whichever works, so a
laptop with Tailscale moves between home, office and a cafe by itself.

For a hub on a server, or behind a router that forwards port 6738, add its public address.
It is kept for later codes:

```sh
usagestat hub pair --address 203.0.113.5
```

If a computer cannot connect, check that the hub's firewall allows TCP port 6738. On Fedora
Server, for example: `sudo firewall-cmd --permanent --add-port=6738/tcp && sudo firewall-cmd --reload`.

If the hub's only address changes, its computers lose it. Pair them again, which keeps their
settings and usage, or give the hub a fixed address.

Optional settings in `config.toml`:

```toml
[hub]
listen = "0.0.0.0:6738"                  # or one address, or "off" for a proxy only
addresses = ["203.0.113.5", "https://hub.example.com"]
```

### Through a proxy

To use a proxy with a public certificate, publish **only `/v1/hub/`** of the daemon's usual
port. Its other routes have no login. The daemon must listen on loopback there, which is
the default. With [Caddy](https://caddyserver.com):

```caddyfile
hub.example.com {
	handle /v1/hub/* {
		reverse_proxy 127.0.0.1:6736
	}
	handle {
		respond 404
	}
}
```

Then `usagestat hub pair --address https://hub.example.com`. Check from another computer
that the first of these says `401` and the rest `404`:

```sh
for path in v1/hub/snapshot v1/usage dashboard v1/settings; do
  curl -s -o /dev/null -w "%{http_code} $path\n" https://hub.example.com/$path
done
```

## How usage is combined

- **Limits** of one account used on several computers appear once, with the newest
  reading. They are never added up. UsageStat recognises an account only for Claude
  and Codex; other providers show one entry for each computer.
- **Costs** from Claude Code, Codex, Gemini CLI and Amp logs are added up per day, in
  UTC, at API rates. Logs do not say which account was used, so two accounts of one
  provider share its total.
- **Billing** reported by a provider stays in its own entry and is never added up.

A computer that has not reported for 20 minutes is marked stale, and its missing days
make the totals a lower bound. After 7 days its limits disappear. Its costs stay until
they are 30 days old.

Two computers that read the same log folder, through NFS or Syncthing for example,
count that usage twice. Let only one of them send usage.

Each computer has a permanent ID in the file `machine-id` in its data folder. After copying a
disk or container image, delete that file in the copy before pairing it. A container whose
logs outlive it must keep that folder too, or its usage counts twice.

## Leave or remove

| Where | Command | Effect |
|---|---|---|
| On the other computer | `usagestat hub leave` | Sends a last report. The hub keeps its costs for 30 days |
| On the hub | `usagestat hub list` | Shows who is paired |
| On the hub | `usagestat hub remove laptop` | Ends its access at once and deletes everything it sent |

End a short-lived container with `usagestat hub leave`.

## Problems

`usagestat hub status` names the cause on either computer.

| Message | What to do |
|---|---|
| The hub was not reached | It names each address it tried. Check the network, firewall and whether the hub is on. While pairing, the code may also be older than 10 minutes |
| Another device or a new certificate | Some other device has the hub's old address, or the hub lost its certificate. In the second case, pair again |
| The hub no longer knows this computer | It was removed, or a copy with the same ID paired after it. Pair again |
| The hub's port is closed | The reason follows. Often another program uses the port: choose another with `listen` |
