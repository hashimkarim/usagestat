# 5. Combining machines

**Unlocks:** scenario 2. The bar needs no change.

**Seam:** the pure function from slice 2, now given several machine records and a
fixed time. It does no I/O, so every rule is a table test.

**Build:** the [combining rules](../contract.md#combining) exactly.

**See:** a hub and two agent machines, where one Claude account is used on both
agents, shows one Claude entry with the newest limits and the sum of both
machines' costs.

**Verify with table tests:**
- Same account on two machines: one entry, newest reading, limits not added.
- Different accounts: two entries with different names and keys.
- No account key: one entry per machine.
- The newest reading failed and an older one succeeded: the success shows until
  it is stale.
- Log estimates add up per provider and date. Billing lines stay in their own entry
  and never enter `costs`.
- A Codex 5-hour window that reset a minute ago is gone, and Weekly keeps its `id`.
- A stale machine makes the dates since its last report incomplete, including
  dates with no rows; a machine that is up to date does not.
- Clock an hour ahead, 7 days silent, token removed, signed-off
  container, failed log scan.
- Any order of reports gives the same document, and keys stay the same as
  machines come and go.

Then run the real three-machine setup and compare the totals by hand with
each daemon's `/v1/local-usage/<provider>/daily`.

**Delegated:** nothing in the rules. A case they do not cover is a gap: update the
contract first.
