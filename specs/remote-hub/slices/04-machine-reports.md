# 4. Machine reports

**Unlocks:** agent machines delivering usage to the hub. The hub stores reports
but does not combine them yet; `machines[]` shows that they arrived.

**Seam:** the report document. Building it from local state and validating it on
arrival are separate pure functions over one shared type in core.

**Commands on the agent machine:**
- `usagestat hub connect <url>` reads the token from a prompt or stdin, saves it,
  and waits for the daemon's first report to succeed. The CLI sends none itself, so
  it cannot report before the logs are scanned.
- `usagestat hub status` shows the address, last success and last error.
- `usagestat hub disconnect` sends a `final` report, then deletes the connection.

The connection is a file in `paths::private_state_dir()`, not `config.toml`, and the daemon notices
changes without a restart.

**Build:** the daemon reports after a poll, at most every 5 minutes. Failures
back off up to 5 minutes; 401 and 403 are logged once and retried at the normal
interval. Each report is complete, so nothing is queued. The hub writes one
private file per machine atomically, and accepts 1 MiB on this route only.

`http_request::read_request` currently reads every body, up to 64 KiB, before any
route runs. Split it into reading the headers and reading the body, so the hub can
check the token and choose the limit in between. Other routes keep their limit
and behaviour.

**See:** connect a second data directory to a local hub and watch it appear in
`machines[]`.

**Verify:**
- The same report twice changes nothing.
- A delayed older report is refused. A reinstall that kept its logs is not counted
  twice. An unfinished scan keeps earlier rows. A `final` report keeps costs and
  disables the token.
- Unknown fields are ignored; malformed and oversized reports change nothing.
- A read token cannot report and a report token cannot read.
- A machine that is both hub and reporter sends only its own usage.
- A report built from seeded secrets, emails, paths and project names contains
  none of them outside displayed provider text.
- Reporting starts no extra probe or log scan.
- Run it for an hour against a real log folder and confirm the daemon's disk
  reads match a daemon that does not report.

**Delegated:** retry details and storage file names.
