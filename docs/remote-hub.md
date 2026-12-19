# Remote hub

See your usage on a computer that runs no agents. One machine, the hub, serves it
over HTTPS. Other agent machines can send theirs to the hub, which combines them.

```text
agent machine ── report ──▶ hub ◀── read ── laptop (UsageStat Bar only)
```

The [contract](../specs/remote-hub/contract.md) has the exact formats and rules.

## Hub

The hub is the machine whose providers you want to see, with the daemon running
(`usagestat daemon enable`). Choose its providers there as usual; other computers
can only hide them. Its name is `machine` under `[sync]` in `config.toml`, or the
host name.

Create one token for each computer. It is shown once:

```sh
usagestat hub token add laptop --role read
```

Tokens work at once, without a restart. The hub is off while it has no tokens, and
it answers only if the daemon listens on a loopback address, which is the default.

### HTTPS

Put an HTTPS proxy in front and publish **only `/v1/hub/`**. The daemon's other
routes have no login: publishing them would show your usage to anyone who can reach
the proxy. Plain HTTP is accepted only on the same computer, even in a private network.

[Caddy](https://caddyserver.com):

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

[Tailscale Serve](https://tailscale.com/kb/1312/serve), inside your tailnet:

```sh
tailscale serve --bg --set-path /v1/hub http://127.0.0.1:6736/v1/hub
```

Then check from another computer. The first must say `401`, the rest `404`:

```sh
for path in v1/hub/snapshot v1/usage dashboard v1/settings; do
  curl -s -o /dev/null -w "%{http_code} $path\n" https://hub.example.com/$path
done
```

## Laptop

In UsageStat Bar, choose the remote hub as the source and enter the address, such as
`https://hub.example.com`, and the read token. The laptop needs no `usagestat`, no
daemon and no logins.

To check without the bar:

```sh
curl -H "Authorization: Bearer $TOKEN" https://hub.example.com/v1/hub/snapshot
```

## More agent machines

On the hub, create a token named after the machine:

```sh
usagestat hub token add agent-1 --role report
```

On the agent machine, with its daemon running:

```sh
usagestat hub connect https://hub.example.com   # asks for the token
usagestat hub status
```

Its daemon then reports every five minutes and retries while the hub is away.
It opens no port. `usagestat hub disconnect` sends a last report and stops.

A machine that has not reported for 20 minutes is marked stale, and its missing days
make the totals a lower bound. After 7 days its limits disappear. Its costs stay until
they are 30 days old.

Use one name for each machine, also for short-lived containers: a machine that reports
under an existing name replaces what was there. End a container with
`usagestat hub disconnect`, which keeps its costs.

## How usage is combined

- **Limits** of one account used on several machines appear once, with the newest
  reading. They are never added up. UsageStat recognises an account only for Claude
  and Codex; other providers show one entry for each machine.
- **Costs** from Claude Code, Codex, Gemini CLI and Amp logs are added up per day, in
  UTC, at API rates. Logs do not say which account was used, so two accounts of one
  provider share its total.
- **Billing** reported by a provider stays in its own entry and is never added up.

Two machines that read the same log folder, through NFS or Syncthing for example,
count that usage twice. Let only one of them report.

## Remove access

```sh
usagestat hub token list
usagestat hub token remove laptop
```

The token stops working with the next request. Without any token left, the hub is off. Removing a machine's token also
deletes everything it reported.

## Problems

`usagestat hub status` names the cause on an agent machine.

| Message | Cause |
|---|---|
| The hub does not accept this token | It was removed, mistyped or replaced, or the machine signed off with it |
| The hub is off | It has no tokens, or its daemon does not listen on loopback |
| No usagestat hub at this address | Wrong address, the hub is older than this feature, or the proxy does not pass `/v1/hub/` |
| The hub has a newer report under this name | Two machines share a token, or this machine's clock went back |

Certificates are checked against the computer's own trusted authorities, so a private
authority works once it is installed there.
