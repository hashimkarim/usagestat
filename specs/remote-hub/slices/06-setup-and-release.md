# 6. Setup guide and release

> Changed 2026-12-20: do this after slice 7. The guide then starts with `usagestat hub pair`,
> and the proxy examples move to a section for public addresses.

**Unlocks:** someone can set this up without reading the code.

**Build:** `docs/remote-hub.md` with both scenarios, a Tailscale Serve and a Caddy
example that publish only `/v1/hub/`, token removal, and the known limits,
including shared log folders and giving each
short-lived container its own machine name. Update `PRIVACY.md` for what reports contain and
where the hub stores it, plus both READMEs and changelogs. The bar's guide links
here instead of repeating it.

**Order:** release the daemon first, then the bar. Until then the bar's hub
setting would point at a server that does not exist. After the daemon release,
update the website and confirm installed daemons run the new version.

**Verify:**
- Follow the guide on a clean hub, agent machine and laptop.
- From another device, confirm that `/v1/usage`, `/dashboard` and `/v1/settings`
  are unreachable through both proxy examples.
- Remove the laptop's token while another remains: the laptop says the token was
  rejected. Remove the last one: it says the hub is not set up (`hub_disabled`).

**Ask the user before** publishing either release.
