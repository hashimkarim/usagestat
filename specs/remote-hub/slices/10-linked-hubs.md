# 10. Linked hubs

**Unlocks:** the overview's case. Computers on separate networks appear on both hubs, and only the
hubs need to reach each other.

- One pairing links two hubs in both directions; only one must be able to reach the other.
- Hubs exchange each computer's report, never combined totals. Each does its own combining.
- A hub shares only computers paired with itself, never ones learned from another hub. That makes
  loops impossible. Three hubs need three links.
- A computer known both directly and through a link, or through several links, counts once: the
  report with the highest `sequence` wins. The sequence comes from the computer itself, so hubs agree.
- Each exchange lists the sender's current computers. One that is gone is removed, unless the
  receiver also knows it another way. "Remove everywhere" removes it at both.
- A broken link leaves the last reports, which go stale by the normal rules.

**Design first:** the wire format. Add it to the contract before building.

**Verify:** the overview's case with ten simulated computers; links cut and restored; a laptop that
changes hubs; a computer removed at one hub while the link is down.
