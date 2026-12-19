# 1. Account identity and safe snapshots

**Unlocks:** knowing when two readings describe the same limit, stable entry keys,
and a snapshot that is safe to send.

**Seam:** a private record beside each cached snapshot, written in the same atomic
save, with the account key, the metric lines that came from local logs, and each
progress line's stable `id`. One core function derives the key from provider ID and
parts; plugins supply the parts through one host call and never emit them. A second
pure function turns a snapshot and its record into the contract's snapshot.

**Build:** Claude and Codex as listed in the
[contract](../contract.md#account-key). Claude already loads both UUIDs in
`claude_quota.rs`, but its other authentication paths must supply the same parts
or none. Claude answers from a 5-minute cache between requests, so that cache must
keep the key too, and a failed identity lookup must not be remembered. Codex needs
`chatgpt_account_id` and `chatgpt_user_id` from its ID token; both were present in a
real login on 2026-12-19. A token refresh can renew the access token without the ID
token, so check that both still name the same workspace.

**See:** a test prints the contract snapshot for the existing fixtures.

**Verify:**
- The same login on two paths or machines yields the same key.
- Two Codex users in one workspace yield different keys; so do two Claude
  organizations under one account.
- A cached Claude answer keeps the key. A missing part yields no key. Switching accounts changes the key; a failed
  probe does not.
- Raw parts do not appear in snapshots, cache, logs or HTTP responses, and the key
  itself does not appear in `/v1/usage` or `usagestat --json usage`.
- Claude billing lines named Today survive; estimated ones are removed.
- Two Codex windows with the same label have different `id`s.
- Old caches without the field still load.

**Must stay green:** native, provider and bar-contract tests.

**Delegated:** host call name and internal types.

**Reslice if:** the Codex user ID turns out to be unreliable. Ship Claude first and
leave Codex without a key rather than using the workspace ID alone.
