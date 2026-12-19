# 2. Hub read API

**Unlocks:** scenario 1 on the server side.

**Seam:** a `hub` module in the daemon owns `/v1/hub/` the way `run_usage` owns
its routes. It has three parts: client tokens, a store of machine records, and a
pure function from records to the snapshot document. The hub's own usage enters
as an ordinary machine record, so slice 5 adds machines without a second path.

**Commands:**
- `usagestat hub token add <name> --role read|report` prints the token once.
- `usagestat hub token list` shows names and roles, never tokens.
- `usagestat hub token remove <name>` takes effect on the next request.

Tokens are 32 random bytes, stored only as SHA-256 hashes in a private
`hub-clients.json` in `paths::private_state_dir()`. Only the CLI writes that file,
so the daemon cannot restore a removed token. Comparison is constant-time. With no
clients, or a listener that is not loopback, every route returns
`hub_disabled`, and `token add` says why.

**Build:** the snapshot route for the hub's own providers. Costs come straight from
the daemon's UTC log summary, with a record of whether the last scan was complete.
That scan currently skips unreadable folders without saying so. The 128-connection
limit applies whenever the hub has clients, including ones added after startup.

**Fix first:** `start_usage_summarizer` matches `provider.id` against `claude`,
`codex` and so on, but a named instance has its own ID. With only named instances
configured, their logs are never summarized. Match `plugin_id` when it is set, and
scan each source once.

**See:** `curl -H "Authorization: Bearer …" http://127.0.0.1:6736/v1/hub/snapshot`
returns a document with the fixture's shape.

**Verify:**
- The response validates against the fixture's fields and types.
- Missing, wrong, removed, duplicated and wrong-role credentials get the
  documented errors. No route answers without a token, including `OPTIONS`.
- Responses have no `Access-Control-*` header.
- Costs equal the daemon's own daily log report for the same days.
- A failed or unfinished scan gives unknown amounts, never a known zero.
- Two named Claude instances and no plain one still give Claude costs.
- Errors, including malformed requests, have no CORS header either.
- Existing routes return byte-identical bodies with the hub on and off.
- A request reads only cached state and starts no probe.

**Delegated:** file layout inside the module.
