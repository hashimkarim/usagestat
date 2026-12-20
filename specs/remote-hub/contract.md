# Hub contract, version 1

The daemon implements this and `usagestat-bar` consumes it. Change this file
first, then the fixture, then code in both repositories.

## Roles of a computer

- A **hub** combines usage and serves it. Collecting its own usage is optional.
- A **peer** joins a hub with a pairing code. A usagestat backend can send its own
  usage and view everyone's. UsageStat Bar without a backend only views.
- A peer may join several hubs. It sends the same report to each.

## Machine ID

Every backend and every bar that pairs by itself creates one ID, 32 lower-case
hexadecimal characters from a secure random source, the first time it needs one. It
keeps it in its private files for good and uses it with every hub. A hub uses its own
backend's ID as its `hub.id`.

- The ID names the computer in every document and key. It is not a secret.
- The display name is separate. The peer proposes its host name, and the owner can
  choose another. Hubs may know one computer under different names.
- A hub ties the ID to the credential at pairing. A report cannot name another machine.
- Pairing an ID again replaces its earlier credential and keeps its data and name.
  Two computers with one ID (a cloned disk or container image) therefore replace each
  other, and the first one gets `invalid_token`.

Machine names match `[a-z0-9][a-z0-9_-]{0,63}`. A peer lower-cases its host name and
replaces other characters with `-`. If the hub or another of its peers has the name, the hub
appends `-2`, `-3` and so on.

## Transport

A hub is reached in two ways. Both serve only `/v1/hub/`, from any network.

| | Own listener | Through a proxy |
|---|---|---|
| Address | `https://<host>:6738` | An HTTPS origin the owner names, optionally with a path prefix |
| `trust` | `pin` | `ca` |
| Certificate | The hub's own, self-signed | One from an authority the client's system trusts |
| In the hub | All IPv4 interfaces, port 6738 by default (6737 is the development daemon's) | The daemon's existing loopback listener |

- The own listener is open while the hub has a peer or an unused, unexpired code, and
  closed otherwise. On it every path outside `/v1/hub/` is a 404 with no body, and
  no other route of the daemon can be reached. It works whatever address the daemon's main listener has.
- On it every answer but a 204 has a `Content-Length`, none is chunked, and the connection
  closes afterwards. A proxy may answer differently.
- A closed port gives no reason. When nothing answers at any address, a client that is
  pairing also says that the code may be older than 10 minutes.
- Plain HTTP is accepted only for `127.0.0.1` and `[::1]`. Embedded credentials,
  queries and fragments in an address are rejected.
- Clients do not follow redirects, so a token cannot be sent to another host.
- Responses are JSON with `Cache-Control: no-store`. No route or error under
  `/v1/hub/` sends CORS headers.
- Clients ignore unknown fields. An unknown `schema` is an error that tells the
  user which side to update.

### The pin

The hub creates its key and certificate once and keeps them. It never replaces them by
itself: if they cannot be read, the own listener stays closed and the hub says why.
A new certificate means pairing every peer again.

`pin` is the lower-case hexadecimal SHA-256 of the DER certificate. For a `pin` address:

- The certificate must match the pin on every connection, before any request is sent.
  One that the system trusts but that does not match is refused.
- Name, issuer and dates are not checked. The handshake signature is: the certificate
  is public, so a match without proof of its key says nothing.

A `ca` address uses the system's normal checks and ignores the pin.

### Addresses

An address is `{url, trust}`. A hub lists the address of its default route, its
Tailscale address if it has one, and those its owner adds. It never lists loopback,
link-local, container or virtual machine networks on its own. If its owner makes it
listen on one address only, it lists that one and the added ones.

The owner adds either `host` or `host:port`, which leads to the own listener (`pin`), or an
`https://` URL, which leads to a proxy (`ca`). The first is for port forwarding and for
cloud servers, which often do not know their public address.

Clients try the address that worked last, then the others in order, and go on when one
has not connected within 3 seconds or fails its certificate check. An answer from the
hub, including an error, ends the search. Nothing but the hub's certificate (or its
authority) decides whether an address is right, so a stranger's device at a saved
private address receives nothing.

The snapshot repeats the current addresses. Clients replace their saved list with it, so
a peer that can still reach one address learns the others. They ignore an empty list, which a
hub sends while its settings are wrong or it has no network.

## Pairing

`usagestat hub pair` prints a code:

```text
usagestat-pair:<base64url without padding of the JSON below>
```

| Field | Meaning |
|---|---|
| `v` | 1. A client refuses another value and says which side to update |
| `secret` | 32 lower-case hexadecimal characters, random |
| `pin` | The hub's certificate |
| `addresses` | As above, at least one |

A code works once and for 10 minutes. The hub keeps only the secret's SHA-256. Clients
ignore white space around and inside a pasted code. A code is a password until it is
used: it is read from standard input or a field, never from command arguments, and never logged.

`POST /v1/hub/pair` needs no token and accepts at most 4 KiB:

| Field | Meaning |
|---|---|
| `schema` | `usagestat.hub-pair.v1` |
| `secret` | From the code |
| `token` | 64 lower-case hexadecimal characters the peer just made from a secure random source |
| `peer` | `{id, name, kind}`; `kind` is `backend` or `bar` |
| `access` | What the peer wants: any of `read`, `report` |

The answer, status 200, has the schema `usagestat.hub-paired.v1`:

| Field | Meaning |
|---|---|
| `hub` | `{id, name, version, addresses}` |
| `name` | The name the hub gave this peer |
| `access` | What was granted: the wanted access that the code allows |

The peer makes the token and the hub keeps its SHA-256, so a lost answer is harmless: the
same code with the same token and ID gets the same answer until the code expires.
If that peer has been removed in the meantime, it gets `code_used`.
The peer saves the connection only after that answer. Only a 200 uses up a code.

`access` is a set. A bar gets `read`. A backend gets `read` and `report` unless the code
was made with `--view-only`. A peer that does not want to send simply stops reporting.

[fixtures/pairing.json](fixtures/pairing.json) has a code with its content, a request and its answer.

## Requests

Every request but pairing sends `Authorization: Bearer <token>`.

| Route | Access | Result |
|---|---|---|
| `POST /v1/hub/pair` | a code | The answer above |
| `GET /v1/hub/snapshot` | `read` | The document below |
| `PUT /v1/hub/report` | `report` | 204 |

| Status | `error` | Meaning for the client |
|---|---|---|
| 400 | `invalid_pairing` | Malformed or oversized pairing request, or an unknown schema |
| 401 | `invalid_code` | The hub does not know this code |
| 409 | `code_used` | Another computer has used it |
| 409 | `same_machine` | The peer has the hub's own machine ID: it is the hub, or a copy of it |
| 410 | `code_expired` | Too old. Known for a day after it expires, then `invalid_code` |
| 403 | `access_denied` | The code or token does not allow this |
| 429 | `too_many_attempts` | More than 10 unknown codes in a minute from one address. A known code is never refused for this, since behind a proxy all computers share one address |
| 401 | `invalid_token` | Missing, wrong or removed token |
| 404 | `hub_disabled` | No peers and no known code |
| 400 | `invalid_report` | Malformed, oversized or unknown report schema |
| 409 | `old_report` | The hub already has a newer report from this machine |
| 502, 503, 504 | any or none | Temporarily unavailable, whatever the body says. A proxy sends these while the hub restarts |

Any other status, a successful body that is not JSON, or a 404 without `hub_disabled` means
the address is wrong, the server is older than the hub feature, or a proxy
answered instead. Clients report it as "No usagestat hub at this address", with
the HTTP status.

## Snapshot

`schema` is `usagestat.hub.v1`. All times are RFC 3339 UTC.

| Field | Meaning |
|---|---|
| `generatedAt` | When the hub built this response |
| `hub` | `{id, name, version, addresses}` |
| `machines[]` | `{id, name, lastReportAt, stale, hub}`, the hub first, then by name; names are unique. The hub itself has `hub: true`, and is listed only if it collects usage |
| `providers[]` | Entries in display order |
| `costs` | Map from `providerId` to a cost summary |

Each `providers[]` entry:

| Field | Meaning |
|---|---|
| `key` | Stable unique key. Clients save pins and settings under it |
| `providerId` | Base plugin ID such as `claude`; selects icon and cost |
| `displayName` | Unique within the document |
| `machines` | IDs of machines that use this account |
| `stale` | The reading is more than 20 minutes old |
| `statusPageUrl`, `usageDashboardUrl` | HTTPS links, or null |
| `snapshot` | The existing `UsageSnapshot` JSON, with the differences below |

Differences from the local `UsageSnapshot`:

- Lines the collector produced from local logs (such as Today and Usage Trend)
  are left out when the provider has a `costs` value, because they describe one
  machine. The collector marks them; labels are not enough, since Claude uses the
  same ones for real billing. Every other line stays, including billing, so a
  client shows all lines it receives.
- Each progress line has an `id`, unique in the snapshot and stable over time.
  Clients save window choices under it, never by position. It is the provider's
  own window name where there is one, because labels can repeat.
- Progress lines whose `resetsAt` has passed are left out, `pace` is null, and
  `resetWindows` lists their labels so a client can say it is waiting for a new
  reading. Clients apply the same rule to data they hold while offline.

- `state` is always present. A reading from before states existed gets `failed` if its
  `source` is `error`, otherwise `ready`. `no-data` and `unsupported` are neutral
  messages, not errors. Clients still accept a missing or unknown `state`, as
  `ready`, rather than reject the document.

`snapshot.providerId` is always the base ID, equal to the entry's `providerId`,
even when the reporting machine configured several instances. Clients identify an
entry only by `key`.

Two accounts of one provider share that provider's single `costs` value, because
logs do not name the account. Clients may show it on both entries but must not
add it up across entries.

`costs` holds API-rate estimates from local logs, added up across machines. It
covers only providers whose logs the daemon reads itself (its `LocalSource`
providers: Claude, Codex, Gemini and Amp). Real billing is never added to it or
combined between machines; it stays in the entry that reported it.

A value has the fields `usagestat --json cost` prints (`provider`, `currency`,
`periodDays`, `timeZone`, `daily[]` with `totalCost`, `totals`), plus `machines`
(IDs included). `period` is always 30 days. Amounts can differ from that command,
which prefers billing and may contain older rows in local dates. A provider
without log data is absent. `costKnown: false` or `tokensKnown: false` means the
amount is a lower bound.
Dates are UTC, so a client picks Today and Yesterday by UTC date. A date without
a `daily` row means no usage was recorded, so it is zero. When that is uncertain
the hub sends a row with `costKnown: false`, even if its amount is zero.

### Keys

- Known account: `<providerId>:a-<first 12 characters of accountKey>`.
- Unknown account: `<providerId>:m-<machine id>-<instance>`, where `instance` is
  the first 8 hexadecimal characters of the SHA-256 of that machine's configured
  provider key.

A reading without an identity, failed or not, keeps the last known `accountKey`
while the same credentials are in use. A key therefore does not change because a
provider is unavailable or answered from a cache.

Machine IDs are permanent and the same at every hub, so one entry has one key
wherever it is read. Clients save pins and hidden entries under the key alone, and
connections under `hub.id`.

## Account key

`accountKey` is the lower-case hexadecimal SHA-256 of the UTF-8 string
`usagestat-account-v1`, the provider ID, and the provider's own stable account
parts in a fixed order, joined by a zero byte. The parts must identify whose
limit it is:

| Provider | Parts |
|---|---|
| `claude` | account UUID, organization UUID |
| `codex` | ChatGPT account (workspace) ID, ChatGPT user ID |
| others | none until verified; the reading has no `accountKey` |

The workspace ID alone is not enough for Codex: members of one workspace have
separate limits. Both Codex values are claims in the stored ID token; they count
only if that token names the same workspace as the credentials used for the
reading. Gemini is left out because its quota request also depends on a project
that can be missing or change. A Claude reading taken from the
website has no key either: its IDs have not been compared with the API's. If any part is missing there is no key. API keys and tokens are
never used as parts.

The key is kept beside the cached snapshot, never inside `UsageSnapshot`, because
the daemon's existing open routes return that object to any website.

## Machine report

`schema` is `usagestat.hub-report.v1`, at most 1 MiB.

| Field | Meaning |
|---|---|
| `sequence` | Increases with every report: the current Unix time in milliseconds, or the last one sent plus one if that is larger |
| `version` | Reporting usagestat version |
| `final` | Optional; true in the last report before the machine signs off |
| `readings[]` | `{instance, providerId, displayName, accountKey?, statusPageUrl, usageDashboardUrl, snapshot}` for every enabled instance |
| `sources[]` | `{providerId, complete, daily[]}` for each `LocalSource` provider |

Each reading's `snapshot` is the object served to clients, with two differences: lines
from local logs carry `estimated: true`, and expired limits are still present with
an empty `resetWindows`. The hub decides both when it answers, so it removes
the flag, the lines that `costs` replaces and the limits that have ended since. In
reports, `daily[]` rows have the fields shown in the fixture except `modelBreakdowns`
and `requests`.

`daily[]` holds the last 30 UTC days from the daemon's own log summary, not from
the mixed `usage_daily.json` store, which can contain local dates. `complete` is
true only if the latest scan finished and read every folder and file. A scan that
has not finished yet, or failed, is not zero usage.

The machine is identified by its token, through the ID given at pairing. A report
contains only that machine's own usage, never usage it received as a hub.

The hub refuses a lower `sequence` with `old_report` and accepts a repeat of the
current one without change. Otherwise the report replaces everything the hub holds
for that machine, with two exceptions:

- A source with `complete: false` and no rows keeps its earlier rows, marked
  incomplete, so a restarting daemon cannot erase history.
- For each instance the hub keeps the newest reading and, separately, the newest
  one with usable limits. A different `accountKey` discards the earlier one, so a
  switched account never shows old limits.

Replacement is deliberate: a reinstalled agent that still has its logs would
otherwise be counted twice. That needs the same machine ID, so a container whose logs
outlive it must keep usagestat's private files too. A `final` report keeps the machine's
costs for 30 days, removes its readings and disables its token: later requests get
`invalid_token`, except a repeat of that last report. Pairing the same ID again makes the
machine active with its next report.

## Combining

**Limits.** Group the kept readings by `providerId` and `accountKey`; an instance
without a key is its own group. Show the newest reading with usable limits, which
means at least one progress line that has not expired; a badge saying "no data" is
not one. If that reading is stale and a newer error exists, show the error. A
provider that has no limits at all shows its newest reading. `fetchedAt` more than
5 minutes in the future is treated as the time of receipt.

**Costs.** For each `LocalSource` provider and UTC date, add up the machines' rows.
Set `costKnown` and `tokensKnown` to false, adding a zero row if there is none, when
a machine that has this source is missing usage for that date: its source is not
`complete`, or it is stale and last reported before the date ended.

**Names.** Use the hub's configured display name for an account, otherwise the
reporting machine's. If two entries share a name, add the plan; if they still
match, add the machine name, then `#2`, `#3` in key order.

**Order.** The hub's own provider order, then the rest by name and key.

**Expiry.** A machine silent for 7 days counts as retired. It loses its readings and
no longer makes newer dates incomplete. Its costs stay until they leave the 30-day
window. `usagestat hub remove` deletes everything the machine reported
with the next request to the hub.
