# 8. Peers that send and view

**Unlocks:** a computer with usagestat pairs once, and its bar shows everyone's usage.

- The backend fetches the snapshot as well as sending reports, keeps the last one, and serves
  it to its own bar. The bar then needs no pairing of its own.
- A backend may join several hubs. It sends to every one it can reach and views the first that
  answers. Hubs that are not linked each show only their own computers.
- A switch stops sending without pairing again.
- With no hub in reach, the bar shows live local usage, and the last combined view marked old.

**Design first:** the local route and its protection (the daemon's open routes can be read by any
website, so this must not be one of them), and how the bar lets the user choose between this
computer and everything. Add both to the contract before building.

**Verify:** the laptop of the overview's case, with two separate hubs: it appears once in each, and
moving between networks needs no action.
