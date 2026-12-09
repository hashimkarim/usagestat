const { test } = require("node:test");
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const { load, lines, metric, response } = require("./provider-sync-harness.cjs");
const { providerHarness } = require("./provider-harness.cjs");

const credentials = { accessToken: "fixture", expiresAt: 1999999999999, scopes: ["user:profile"], subscriptionType: "pro" };
const quota = { five_hour: { utilization: 10 }, seven_day: { utilization: 25 } };

function oauth(usage, extra = {}) {
  return load("claude", { credentials, command: extra.command, files: extra.files, now: extra.now, request: (req) => {
    if (req.url.endsWith("/api/oauth/profile")) return response(extra.profile ? { organization: extra.profile } : {});
    if (req.url.includes("/oauth/usage")) extra.onUsage && extra.onUsage(req);
    return response(usage);
  } });
}

test("Claude shows the weekly product breakdown after Weekly, largest share first", () => {
  const result = oauth({ ...quota, seven_day_breakdown: { rows: [
    { key: "chat", display_name: "Claude chat", percent: 30 },
    { key: "code", display_name: " Claude Code ", percent: 62.5 },
    { key: "design", percent: 7.5 },
    { key: "cowork", display_name: "Cowork", percent: 0 },
  ] } }).probe();
  const labels = lines(result).map((line) => line.label);
  const weekly = labels.indexOf("Weekly");
  assert.deepEqual(labels.slice(weekly + 1, weekly + 5), ["Usage breakdown", "Claude Code", "Claude chat", "design"]);
  assert.equal(metric(result, "Claude Code").value, "62.5%");
  assert.equal(metric(result, "Claude chat").value, "30%");
  assert.equal(metric(result, "Cowork"), undefined);
});

test("Claude drops the whole breakdown when any row is invalid or shares do not compose the week", () => {
  for (const rows of [
    [{ key: "code", percent: 60 }, { key: "chat", percent: 30 }],
    [{ key: "code", percent: 60 }, { key: "code", percent: 40 }],
    [{ key: "code", percent: 99 }, { key: "", percent: 1 }],
    [{ key: "code", percent: 101 }],
  ]) {
    const result = oauth({ ...quota, seven_day_breakdown: { rows } }).probe();
    assert.equal(metric(result, "Usage breakdown"), undefined);
    assert.equal(metric(result, "Weekly").used, 25);
  }
  // Whole-number shares may round up to 2 points away from 100.
  const rounded = oauth({ ...quota, seven_day_breakdown: { rows: [{ key: "a", percent: 34 }, { key: "b", percent: 34 }, { key: "c", percent: 34 }] } }).probe();
  assert.equal(metric(rounded, "a").value, "34%");
});

test("Claude shows uncapped extra usage as this month's spend, including $0", () => {
  const result = oauth({ ...quota, extra_usage: { is_enabled: true, used_credits: 0, monthly_limit: null } }).probe();
  assert.equal(metric(result, "Extra usage spent").value, "$0 this month (resets Oct 1)");
  const capped = oauth({ ...quota, extra_usage: { is_enabled: true, used_credits: 0, monthly_limit: 5000 } }).probe();
  assert.equal(metric(capped, "Extra usage spent").value, "$0 / $50 (0% used, resets Oct 1)");
});

test("Claude keeps the last spend reading on hourly reset-grant polls that skip spend", () => {
  const first = oauth({ ...quota, extra_usage: { is_enabled: true, used_credits: 1250, monthly_limit: null } });
  first.probe();
  const later = load("claude", { credentials, files: Object.fromEntries(first.files), now: "2026-09-05T13:10:00Z", request: (req) => {
    if (req.url.includes("/oauth/usage")) assert.ok(req.url.includes("skip_spend=1"));
    return response({ ...quota, extra_usage: { is_enabled: true, used_credits: 0, monthly_limit: null } });
  } });
  assert.equal(metric(later.probe(), "Extra usage spent").value, "$12.50 this month (resets Oct 1)");
});

test("Claude labels Max tiers as Max or Ultra and Enterprise extra usage as Spend", () => {
  const plan = (type, tier) => oauth(quota, { profile: { organization_type: type, rate_limit_tier: tier } }).probe().plan;
  assert.equal(plan("claude_max", "default_claude_max_5x"), "Max");
  assert.equal(plan("claude_max", "default_claude_max_20x"), "Ultra");
  assert.equal(plan("claude_max", "default_claude_ultra"), "Ultra");
  assert.equal(plan("claude_team", "default_claude_team_5x"), "Team 5x");
  const enterprise = oauth({ ...quota, extra_usage: { is_enabled: true, used_credits: 1250, monthly_limit: null } },
    { profile: { organization_type: "claude_enterprise" } }).probe();
  assert.equal(enterprise.plan, "Enterprise");
  assert.equal(metric(enterprise, "Spend").value, "$12.50 this month (resets Oct 1)");
  assert.equal(metric(enterprise, "Extra usage spent"), undefined);
});

test("Claude web plan uses the selected organization's membership tier before the account tier", () => {
  const web = (account) => load("claude", { source: "web", provider: { cookieHeader: "sessionKey=web-token" }, request: (req) => {
    if (req.url.endsWith("/organizations")) return response([{ uuid: "org-b" }]);
    if (req.url.endsWith("/account")) return response(account);
    return response(quota);
  } }).probe().plan;
  assert.equal(web({ rate_limit_tier: "free", memberships: [{ organization: { uuid: "org-a", rate_limit_tier: "claude_pro" } },
    { organization: { uuid: " org-b ", rate_limit_tier: "claude_max_20" } }] }), "Claude Max 20x");
  assert.equal(web({ rate_limit_tier: "claude_pro", memberships: [{ organization: { uuid: "org-b" } }] }), "Claude Pro");
});

test("Claude reads the OAuth user-agent version from the install layout without launching the CLI", () => {
  const app = oauth(quota, {
    files: { "/test/home/.local/share/claude/versions/2.1.99": "", "/test/home/.local/share/claude/versions/2.1.300": "",
      "/test/home/.local/share/claude/versions/latest.tmp": "" },
    command: () => assert.fail("installed version needs no process"),
    onUsage: (req) => assert.equal(req.headers["User-Agent"], "claude-code/2.1.300"),
  });
  assert.equal(metric(app.probe(), "Weekly").used, 25);
});

test("Claude launches `claude --version` at most once a day, caching failures too", () => {
  let runs = 0;
  const first = oauth(quota, { command: () => { runs++; return { status: 0, stdout: "2.1.283 (Claude Code)\n" }; },
    onUsage: (req) => assert.equal(req.headers["User-Agent"], "claude-code/2.1.283") });
  first.probe();
  const later = oauth(quota, { files: Object.fromEntries(first.files), now: "2026-09-05T18:00:00Z",
    command: () => { runs++; return { status: 1, stdout: "" }; },
    onUsage: (req) => assert.equal(req.headers["User-Agent"], "claude-code/2.1.283") });
  later.probe();
  assert.equal(runs, 1);
  const failed = oauth(quota, { command: () => { runs++; throw new Error("not installed"); } });
  failed.probe();
  oauth(quota, { files: Object.fromEntries(failed.files), now: "2026-09-05T12:10:00Z",
    command: () => { runs++; return { status: 0, stdout: "2.1.1" }; },
    onUsage: (req) => assert.equal(req.headers["User-Agent"], "claude-code/2.1.0") }).probe();
  assert.equal(runs, 2);
});

test("Claude names its Keychain service from CLAUDE_SECURESTORAGE_CONFIG_DIR before CLAUDE_CONFIG_DIR", () => {
  const hash = (value) => crypto.createHash("sha256").update(value.normalize("NFC"), "utf8").digest("hex").slice(0, 8);
  const services = (env) => {
    const read = [];
    const h = providerHarness("claude", { platform: "macos", env, host: {
      crypto: { sha256: (v) => crypto.createHash("sha256").update(v).digest("hex"),
        sha256Hex: (v) => crypto.createHash("sha256").update(v, "utf8").digest("hex") },
      keychain: { readGenericPasswordForCurrentUser: (service) => { read.push(service); return null; } },
    } });
    try { h.probe(); } catch (_) { /* No credentials are configured. */ }
    return [...new Set(read)];
  };
  assert.deepEqual(services({ CLAUDE_SECURESTORAGE_CONFIG_DIR: "/secure dir", CLAUDE_CONFIG_DIR: "/profile" }),
    ["Claude Code-credentials-" + hash("/secure dir")]);
  assert.deepEqual(services({ CLAUDE_CONFIG_DIR: "/profile" }), ["Claude Code-credentials-" + hash("/profile")]);
  assert.deepEqual(services({}), ["Claude Code-credentials"]);
});
