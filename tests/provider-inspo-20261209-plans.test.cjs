const { test } = require("node:test");
const assert = require("node:assert/strict");
const { load, lines, metric, response } = require("./provider-sync-harness.cjs");

const zaiQuota = { success: true, code: 200, data: { planName: "Pro", limits: [{ type: "TOKENS_LIMIT", unit: 3, number: 5, percentage: 10 }] } };

test("Z.ai lists unexpired rate-limit resets read-only with UTC+8 expiries", () => {
  const app = load("zai", { env: { ZAI_API_KEY: "key" }, request: (req) => {
    if (req.url.includes("/customer-package-reset/list")) {
      assert.equal(req.method, "GET");
      assert.ok(req.url.endsWith("?targetType=PERSONAL"));
      return response({ success: true, code: 200, data: {
        fiveHourResets: [
          { available: true, expireTime: "2026-09-06 08:00:00", recordId: 1, grantType: "GIFT" },
          { available: false, expireTime: "2026-09-07 08:00:00", recordId: 2, grantType: "GIFT" },
          { available: true, expireTime: "2026-09-01 08:00:00", recordId: 3, grantType: "GIFT" },
        ],
        weekResets: [{ available: true, expireTime: "2026-09-20 20:00:00", recordId: 4, grantType: "GIFT" }],
      } });
    }
    return response(zaiQuota);
  } });
  const result = app.probe();
  const resets = metric(result, "Rate Limit Resets");
  assert.equal(resets.value, "2 available");
  assert.equal(resets.subtitle, "1 Session · 1 Weekly · earliest expires 2026-09-06T00:00:00.000Z");
  assert.ok(app.requests.every((req) => req.method === "GET" && !req.url.includes("/use")));
});

test("Z.ai keeps quotas when the reset list is malformed or unavailable", () => {
  for (const body of [{ success: true, data: { fiveHourResets: [{ available: true, expireTime: "2026-02-30 08:00:00" }] } }, {}]) {
    const result = load("zai", { env: { ZAI_API_KEY: "key" }, request: (req) =>
      req.url.includes("/customer-package-reset/") ? response(body, body.success ? 200 : 503) : response(zaiQuota) }).probe();
    assert.equal(metric(result, "Session").used, 10);
    assert.equal(metric(result, "Rate Limit Resets"), undefined);
  }
});

test("Z.ai names a missing Coding Plan and in-band 401 instead of a generic parse error", () => {
  const noPlan = load("zai", { env: { ZAI_API_KEY: "key" }, request: () => response({ success: false, code: 500, msg: "No active coding plan for this account" }) });
  assert.throws(noPlan.probe, /No active GLM Coding Plan/);
  const rejected = load("zai", { env: { ZAI_API_KEY: "key" }, request: () => response({ success: false, code: 401, msg: "token expired" }) });
  assert.throws(rejected.probe, /API key invalid/);
});

function litellm(user, teamInfo) {
  return load("litellm", { provider: { apiKey: "fixture", settings: { baseURL: "https://proxy.example" } }, request: (req) => {
    if (req.url.endsWith("/key/info")) return response({ info: { user_id: "u", team_id: "t" } });
    if (req.url.includes("/user/info")) return response(user);
    if (req.url.includes("/team/info")) return teamInfo ? response(teamInfo) : response({}, 500);
    return response({}, 404);
  } });
}

test("LiteLLM team keys use the member's team budget and team spend as the personal budget", () => {
  const app = litellm({ user_info: { user_id: "u", spend: 999 }, teams: [{ team_id: "t", team_alias: "Core", spend: 40, max_budget: 400,
    team_memberships: [{ user_id: "other", spend: 1, litellm_budget_table: { max_budget: 5 } },
      { user_id: "u", spend: 12.5, litellm_budget_table: { max_budget: 50, budget_reset_at: "2026-10-01T00:00:00Z" } }] }] });
  const result = app.probe();
  const personal = metric(result, "Personal budget");
  assert.equal(personal.used, 25);
  assert.equal(personal.detail, "$12.50 / $50.00");
  assert.equal(personal.resetsAt, "2026-10-01T00:00:00.000Z");
  assert.equal(metric(result, "Team budget").used, 10);
  assert.ok(!app.requests.some((req) => req.url.includes("/team/info")));
});

test("LiteLLM completes a member budget from the team default and drops it when that read fails", () => {
  const user = { user_info: { user_id: "u", spend: 999 }, teams: [{ team_id: "t", spend: 40, team_memberships: [{ user_id: "u", spend: 3 }] }] };
  const completed = litellm(user, { team_id: "t", team_info: { team_id: "t", team_memberships: [{ user_id: "u", spend: 3 }],
    team_member_budget_table: { max_budget: 30 } } }).probe();
  assert.equal(metric(completed, "Personal budget").used, 10);
  const failed = litellm(user, null).probe();
  assert.equal(metric(failed, "Personal budget"), undefined);
  // Never pair a member limit with the user-wide spend.
  assert.equal(metric(failed, "Personal spend").value, "$999.00");
});

test("OpenRouter reports effective budget, free daily requests, UTC key-cap resets, and plan", () => {
  const app = load("openrouter", { provider: { apiKey: "key" }, request: (req) => {
    if (req.url.endsWith("/credits")) return response({ data: { total_credits: 10, total_usage: 1 } });
    if (req.url.endsWith("/key")) return response({ data: { limit: 20, limit_remaining: 15, limit_reset: "weekly", is_free_tier: false,
      effective_budget: { limit_usd: 50, spend_usd: 12.5, reset_interval: "monthly" },
      free_model_daily_requests: { limit: 1000, used: 40 } } });
    return response({}, 404);
  } });
  const result = app.probe();
  assert.equal(result.plan, "Pay as you go");
  const cap = metric(result, "Key Cap");
  assert.equal(cap.used, 5);
  // NOW is Saturday 2026-09-05; OpenRouter weeks restart Monday 00:00 UTC.
  assert.equal(cap.resetsAt, "2026-09-07T00:00:00.000Z");
  const budget = metric(result, "Budget");
  assert.deepEqual([budget.used, budget.limit, budget.resetsAt], [12.5, 50, "2026-10-01T00:00:00.000Z"]);
  const free = metric(result, "Free Requests");
  assert.deepEqual([free.used, free.limit, free.format.kind, free.resetsAt], [40, 1000, "count", "2026-09-06T00:00:00.000Z"]);
});

test("OpenRouter management keys sum spend across every key page", () => {
  const page = (n, usage) => Array.from({ length: n }, () => ({ usage_daily: usage, usage_weekly: usage * 2, usage_monthly: usage * 3, byok_usage_daily: 0.5 }));
  const app = load("openrouter", { provider: { apiKey: "mgmt" }, request: (req) => {
    if (req.url.endsWith("/credits")) return response({ data: { total_credits: 10, total_usage: 1 } });
    if (req.url.endsWith("/key")) return response({ data: { is_management_key: true, is_free_tier: true, usage_daily: 0.01 } });
    if (req.url.includes("/keys?")) {
      assert.equal(new URL(req.url).hostname, "openrouter.ai");
      return response({ data: req.url.endsWith("offset=0") ? page(100, 0.1) : page(2, 1) });
    }
    return response({}, 404);
  } });
  const result = app.probe();
  assert.equal(result.plan, "Free tier");
  assert.equal(metric(result, "Daily Spend").value, "$12.00 · $51.00 BYOK");
  assert.equal(metric(result, "Monthly Spend").value, "$36.00");
  assert.equal(app.requests.filter((req) => req.url.includes("/keys?")).length, 2);
});

test("Ollama API keys add the account plan and 30-day cloud history with a model split", () => {
  const bucket = (from, cost, groups) => ({ from, until: new Date(Date.parse(from) + 86400000).toISOString(), request_count: 3,
    usage_usd: cost, input_tokens: 600, output_tokens: 400, groups });
  const app = load("ollama", { source: "api", provider: { apiKey: "key" }, request: (req) => {
    if (req.url.endsWith("/api/balance")) return response({ included: { allowance_usd: 20, balance_usd: 15 } });
    if (req.url.endsWith("/api/me")) { assert.equal(req.method, "POST"); return response({ Plan: "pro" }); }
    if (req.url.includes("/api/usage?range=30d&group_by=model")) return response({ granularity: "day", buckets: [
      bucket("2026-09-05T00:00:00Z", 0.5, [{ model: "gpt-oss", request_count: 2, usage_usd: 0.4, input_tokens: 500, output_tokens: 250 },
        { model: "qwen", request_count: 1, usage_usd: 0.1, input_tokens: 100, output_tokens: 150 }]),
      bucket("2026-09-04T00:00:00Z", 1.25),
      bucket("2026-07-01T00:00:00Z", 9),
    ] });
    return response({}, 404);
  } });
  const result = app.probe();
  assert.equal(result.plan, "Pro");
  assert.equal(metric(result, "Today").value, "$0.50 · 1K tokens");
  assert.equal(metric(result, "Today").subtitle, "gpt-oss 75% · qwen 25%");
  assert.equal(metric(result, "Yesterday").value, "$1.25 · 1K tokens");
  const month = metric(result, "Last 30 Days");
  assert.equal(month.value, "$1.75 · 2K tokens");
  // One day lacks model groups, so no 30-day split is invented.
  assert.equal(month.subtitle, "6 requests");
});

test("Perplexity spends recurring, purchased, bonus, then organization credits", () => {
  const credits = { balance_cents: 1700, renewal_date_ts: 1790812800, current_period_purchased_cents: 500, total_usage_cents: 1300,
    credit_grants: [{ type: "recurring", amount_cents: 1000 }, { type: "promotional", amount_cents: 400, expires_at_ts: 1790000000 },
      { type: "promotional", amount_cents: 999, expires_at_ts: 1000 }],
    org_pool_draws_cents: 250, org_user_cap_cents: 5000, is_org_pool_depleted: false };
  const app = load("perplexity", { provider: { cookieHeader: "__Secure-next-auth.session-token=fixture" }, cookieSessionAvailable: true,
    cookieSessionRequest: (req) => {
      const path = new URL(req.url).pathname;
      return path === "/rest/billing/credits" ? response(credits) : response({}, 404);
    } });
  const result = app.probe();
  const labels = lines(result).map((line) => line.label);
  assert.deepEqual(labels, ["API credits", "Recurring credits", "Purchased credits", "Bonus credits", "Organization credits"]);
  assert.deepEqual([metric(result, "Recurring credits").used, metric(result, "Recurring credits").limit], [1000, 1000]);
  assert.equal(metric(result, "Recurring credits").resetsAt, "2026-10-01T00:00:00.000Z");
  assert.deepEqual([metric(result, "Purchased credits").used, metric(result, "Purchased credits").limit], [300, 500]);
  // The expired promotional grant is ignored.
  assert.deepEqual([metric(result, "Bonus credits").used, metric(result, "Bonus credits").limit], [0, 400]);
  // Personal pools leave 600 of the 1700 balance, so the org pool holds 1100 more.
  assert.deepEqual([metric(result, "Organization credits").used, metric(result, "Organization credits").limit], [250, 1350]);
  assert.equal(result.plan, "Pro");
});

test("Perplexity reports a depleted organization pool without a zero-limit bar", () => {
  const app = load("perplexity", { provider: { cookieHeader: "session=fixture" }, cookieSessionAvailable: true,
    cookieSessionRequest: (req) => new URL(req.url).pathname === "/rest/billing/credits" ? response({ balance_cents: 0, total_usage_cents: 0,
      credit_grants: [], org_pool_draws_cents: 0, is_org_pool_depleted: true }) : response({}, 404) });
  const result = app.probe();
  assert.equal(metric(result, "Organization credits").value, "Depleted");
  assert.equal(metric(result, "Recurring credits"), undefined);
});

function cursorMerged(status, extra = {}) {
  return load("cursor", { credentials: { accessToken: extra.token || "token" }, request: (req) => {
    if (req.url.endsWith("GetCurrentPeriodUsage")) return response({ enabled: true, planUsage: { totalPercentUsed: 10 },
      spendLimitUsage: extra.spendLimitUsage });
    if (req.url.endsWith("GetPlanInfo")) return response({ isMerged: extra.merged !== false, planInfo: { planName: "pro" } });
    if (req.url.endsWith("GetComplatCreditBalance")) return response({ usdRemainingCents: 1234 });
    if (req.url.startsWith("https://cursor.com/api/dashboard/v2/usage-status")) return status;
    return response({});
  } });
}

test("Cursor merged accounts read unified credits and on-demand usage status", () => {
  // usage-status needs a cursor.com session derived from the JWT subject.
  const jwt = "x." + Buffer.from(JSON.stringify({ sub: "auth0|user_1" })).toString("base64url") + ".y";
  const app = cursorMerged(response({ availability: "available", monthlyUsage: { usedCents: 450, limitCents: 2000,
    periodStart: "2026-09-01T00:00:00Z", resetsAt: "2026-10-01T00:00:00Z" } }), { token: jwt,
    spendLimitUsage: { individualLimit: 9999, individualUsed: 9999 } });
  const result = app.probe();
  assert.equal(metric(result, "Credits").value, "$12.34 left");
  const onDemand = metric(result, "On-demand");
  assert.deepEqual([onDemand.used, onDemand.limit, onDemand.resetsAt], [4.5, 20, "2026-10-01T00:00:00.000Z"]);
  assert.ok(!app.requests.some((req) => req.url.endsWith("GetCreditGrantsBalance")));
  const status = app.requests.find((req) => req.url.includes("usage-status"));
  assert.equal(status.headers.Cookie, "WorkosCursorSessionToken=user_1%3A%3A" + jwt);
});

const goUsage = { usage: { rolling: { percent: 5 }, weekly: { percent: 10 } } };

test("OpenCode Go uses a Console login with its organization and caches the plan for an hour", () => {
  const auth = { "/test/home/.local/share/opencode/auth.json": JSON.stringify({ opencode: { type: "oauth", access: "console-token", orgId: "org_1" } }) };
  const request = (req) => {
    assert.equal(req.headers.Authorization, "Bearer console-token");
    if (req.url === "https://opencode.ai/console/api/go/status") {
      assert.equal(req.headers["x-org-id"], "org_1");
      return response({ product: "go-plus" });
    }
    assert.equal(req.url, "https://opencode.ai/zen/go/v1/usage");
    assert.equal(req.headers["x-opencode-org-id"], "org_1");
    return response(goUsage);
  };
  const first = load("opencode-go", { files: auth, request });
  const result = first.probe();
  assert.equal(result.plan, "Go Plus");
  assert.equal(metric(result, "Weekly").used, 10);
  const later = load("opencode-go", { files: Object.fromEntries(first.files), now: "2026-09-05T12:30:00Z", request });
  assert.equal(later.probe().plan, "Go Plus");
  assert.ok(!later.requests.some((req) => req.url.includes("/go/status")));
});

test("OpenCode Go falls back to OPENCODE_API_KEY after local sign-ins", () => {
  const app = load("opencode-go", { env: { OPENCODE_API_KEY: "zen-key" }, request: (req) => {
    assert.equal(req.headers.Authorization, "Bearer zen-key");
    assert.equal(req.headers["x-opencode-org-id"], undefined);
    return response(goUsage);
  } });
  const result = app.probe();
  assert.equal(result.plan, "Go");
  assert.equal(app.requests.length, 1);
});

test("Cursor on-demand spend prefers reported spend over limit minus remaining", () => {
  const result = cursorMerged(null, { merged: false,
    spendLimitUsage: { individualLimit: 2000, individualUsed: 700, individualRemaining: 100 } }).probe();
  assert.equal(metric(result, "On-demand").used, 700);
  const derived = cursorMerged(null, { merged: false, spendLimitUsage: { individualLimit: 5000, individualRemaining: 4000 } }).probe();
  assert.equal(metric(derived, "On-demand").used, 1000);
});
