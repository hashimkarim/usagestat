# Hub contract, version 1

The daemon implements this and `usagestat-bar` consumes it. Change this file
first, then the fixture, then code in both repositories.

## Transport

- Base URL is an HTTPS origin, optionally with a path prefix ending before
  `/v1/hub/`. Plain HTTP is accepted only for `127.0.0.1` and `[::1]`. Embedded
  credentials, queries and fragments are rejected.
- Clients verify certificates and do not follow redirects, so a token cannot be
  sent to another host.
- Every request sends `Authorization: Bearer <token>`. Tokens have one role.
- Responses are JSON with `Cache-Control: no-store`. No route or error under
  `/v1/hub/` sends CORS headers.
- Clients ignore unknown fields. An unknown `schema` is an error that tells the
  user which side to update.

| Route | Role | Result |
|---|---|---|
| `GET /v1/hub/snapshot` | read | The document below |
| `PUT /v1/hub/report` | report | 204 |

| Status | `error` | Meaning for the client |
|---|---|---|
| 401 | `invalid_token` | Missing, wrong or removed token |
| 403 | `wrong_role` | The token is for the other role |
| 404 | `hub_disabled` | No clients configured, or the listener is not loopback |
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
| `hub` | `{name, version}` |
| `machines[]` | `{id, name, lastReportAt, stale, hub}`; the hub itself has `hub: true` |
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

Machine names match `[a-z0-9][a-z0-9_-]{0,63}`, and `hub` is reserved. Replacing a
machine's token keeps its ID.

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

The machine is identified by its token. A report cannot name another machine, and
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
otherwise be counted twice. A short-lived container should use its own machine
name. Its `final` report keeps its costs for 30 days, removes its readings and
disables its token: later reports get `invalid_token`, except a repeat of that last one.
Adding a token under the same name again makes the machine active with its next report.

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
window. `usagestat hub token remove` deletes everything the machine reported
with the next request to the hub.
