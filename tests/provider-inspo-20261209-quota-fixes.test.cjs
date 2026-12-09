const {test} = require('node:test');
const assert = require('node:assert/strict');
const {load, lines, metric, response, NOW} = require('./provider-sync-harness.cjs');
const {providerHarness} = require('./provider-harness.cjs');

// Values built inside the plugin sandbox belong to another realm.
const plain = value => JSON.parse(JSON.stringify(value));

function windsurf(planStatus) {
  const harness = providerHarness('windsurf', {settings: {ideVariant: 'windsurf'},
    http: () => ({status: 200, bodyText: JSON.stringify({userStatus: {planStatus: {planInfo: {planName: 'Pro'}, ...planStatus}}})})});
  harness.databases.set(harness.normalize(harness.ctx.host.fs.appSupportPath('Windsurf') + '/User/globalStorage/state.vscdb'), [{value: '{"apiKey":"synthetic"}'}]);
  return harness;
}

test('Windsurf keeps an exhausted window whose remaining percent protobuf omitted', () => {
  // Protobuf omits zero, so an exhausted daily window arrives as a reset only.
  const output = plain(windsurf({weeklyQuotaRemainingPercent: 40, dailyQuotaResetAtUnix: 1785672000, weeklyQuotaResetAtUnix: 1786190400}).probe());
  assert.deepEqual(output.lines.map(line => [line.label, line.used]), [['Daily quota', 100], ['Weekly quota', 60]]);
  assert.equal(output.lines[0].resetsAt, '2026-08-02T12:00:00.000Z');
});

test('Windsurf omits windows with neither a remaining percent nor a positive reset', () => {
  const weeklyOnly = plain(windsurf({weeklyQuotaRemainingPercent: 40, dailyQuotaResetAtUnix: 0}).probe());
  assert.deepEqual(weeklyOnly.lines.map(line => line.label), ['Weekly quota']);
  assert.equal(weeklyOnly.lines[0].resetsAt, undefined);
  assert.throws(() => windsurf({dailyQuotaResetAtUnix: 0}).probe(), /quota data unavailable/);
});

function mistral(usage, options = {}) {
  return load('mistral', {provider: {cookieHeader: 'ory_session_x=fixture; csrftoken=csrf'}, request: req => {
    if (req.url.includes('/api/billing/v2/usage?')) return typeof usage === 'function' ? usage(req) : usage;
    if (req.url.endsWith('/api/billing/credits')) return options.credits || response({}, 404);
    if (req.url.includes('console.mistral.ai')) return options.vibe || response({}, 404);
    return options.page || response({}, 404);
  }});
}
const credits = response({wallet_amount: 20, credit_notes_amount: 0, ongoing_usage_balance: 5, currency: 'EUR'});

test('Mistral keeps credits with unknown spend when billing usage is gone or broken', () => {
  const invalidRows = {completion: {models: {m: {input: [{billing_metric: 'x', billing_group: 'y', value: -1}]}}}};
  for (const usage of [response({}, 404), response({}, 410), response({}, 503), response('<html>not json'), response({detail: 'ok'}), response(invalidRows)]) {
    const result = mistral(usage, {credits}).probe();
    assert.equal(metric(result, 'Monthly spend').value, 'Unavailable');
    assert.equal(metric(result, 'Credit balance').value, 'EUR 15.00');
    assert.equal(metric(result, 'Tokens'), undefined);
  }
});

test('Mistral fails when billing breaks and there is nothing else to show', () => {
  assert.throws(mistral(response({}, 503)).probe, /HTTP 503/);
  assert.throws(mistral(response({detail: 'ok'})).probe, /parse/);
  assert.throws(mistral(response({}, 429), {credits}).probe, /HTTP 429/);
  // A rejected supplemental probe explains an empty result better than the billing status.
  assert.throws(mistral(response({}, 404), {credits: response({}, 401)}).probe, /Session expired/);
});

test('Mistral treats a 200 with an empty billing period as zero, but an unrelated 200 as unavailable', () => {
  const empty = mistral(response({start_date: '2026-09-01', end_date: '2026-09-30', prices: []})).probe();
  assert.equal(metric(empty, 'Monthly spend').value, '€0.0000 this month (EUR)');
  assert.throws(mistral(response({currency: 'EUR'})).probe, /parse/);
});

test('Mistral reads a redirect to the Ory login flow as an expired session', () => {
  const redirect = (location, status = 302) => ({status, bodyText: '', headers: {location}});
  for (const location of ['https://auth.mistral.ai/self-service/login/browser?return_to=x', '//auth.mistral.ai/self-service/login'])
    assert.throws(mistral(redirect(location), {credits}).probe, /Session expired/);
  assert.throws(mistral(redirect('https://admin.mistral.ai/elsewhere')).probe, /HTTP 302/);
  assert.throws(mistral(redirect('https://auth.mistral.ai.evil.test/self-service/login')).probe, /HTTP 302/);
});

function venice(handler) {
  return load('venice', {provider: {apiKey: 'inference-key'}, request: req => {
    assert.equal(req.headers.Authorization, 'Bearer inference-key');
    return handler(req);
  }});
}

test('Venice inference keys fall back to the key rate-limits balance', () => {
  const app = venice(req => req.url.endsWith('/billing/balance') ? response({}, 401)
    : response({data: {accessPermitted: true, balances: {DIEM: '12.5', USD: '3'}}}));
  assert.equal(metric(app.probe(), 'Balance').value, 'DIEM 12.50');
  assert.equal(app.requests[1].url, 'https://api.venice.ai/api/v1/api_keys/rate_limits');
  const usd = venice(req => req.url.endsWith('/billing/balance') ? response({}, 403)
    : response({data: {accessPermitted: true, balances: {DIEM: 0, USD: '4.25'}}})).probe();
  assert.equal(metric(usd, 'Balance').value, '$4.25 USD');
  assert.throws(venice(() => response({}, 401)).probe, /invalid or expired/);
  assert.throws(venice(req => req.url.endsWith('/billing/balance') ? response({}, 401) : response({data: {}})).probe, /parse/);
  assert.throws(venice(req => req.url.endsWith('/billing/balance') ? response({}, 401)
    : response({data: {balances: {DIEM: 1}}})).probe, /parse/);
});

test('Venice blocked keys keep the known balance on a full bar', () => {
  const blocked = venice(req => req.url.endsWith('/billing/balance') ? response({}, 401)
    : response({data: {accessPermitted: false, balances: {DIEM: null, USD: '-1.5'}}})).probe();
  const line = metric(blocked, 'Balance');
  assert.equal(line.type, 'progress');
  assert.equal(line.used, 100);
  assert.match(line.detail, /^-\$1\.50 USD/);
  const admin = venice(() => response({canConsume: false, consumptionCurrency: 'DIEM', balances: {diem: 2, usd: 7}})).probe();
  assert.match(metric(admin, 'Balance').detail, /^DIEM 2\.00/);
  const unknown = venice(() => response({canConsume: false, balances: {}})).probe();
  assert.equal(metric(unknown, 'Balance').type, 'badge');
});

test('xAI live remaining subtracts prepaid credits consumed alongside the invoice', () => {
  function run(coreInvoice) {
    return load('xai', {provider: {apiKey: 'fixture', workspaceId: 'team'}, request: req => {
      if (req.url.endsWith('/prepaid/balance')) return response({total: {val: '-10000'}});
      if (req.url.endsWith('/postpaid/invoice/preview')) return response({coreInvoice});
      return response({timeSeries: []});
    }}).probe();
  }
  assert.equal(metric(run({amountAfterVat: '0', prepaidCreditsUsed: {val: '-700'}}), 'Live remaining (est.)').value, '$93.00');
  assert.equal(metric(run({amountAfterVat: '2500', prepaidCreditsUsed: {val: '-7'}}), 'Live remaining (est.)').value, '$74.93');
  assert.equal(metric(run({amountAfterVat: '2500', prepaidCreditsUsed: null}), 'Live remaining (est.)').value, '$75.00');
  assert.equal(metric(run({amountAfterVat: '2500', prepaidCreditsUsed: {val: 'bad'}}), 'Live remaining (est.)'), undefined);
});

test('Grok shows the pay-as-you-go cap in dollars from cents', () => {
  function grok(config) {
    return load('grok', {env: {GROK_HOME: '/test/grok'}, files: {'/test/grok/auth.json': JSON.stringify({session: {key: 'token'}})},
      request: req => req.url.includes('/billing') ? response({config}) : response({subscription_tier_display: 'SuperGrok'})}).probe();
  }
  const weekly = {type: 'USAGE_PERIOD_TYPE_WEEKLY', start: '2026-09-03T00:00:00Z', end: '2026-09-10T00:00:00Z'};
  assert.equal(metric(grok({currentPeriod: weekly, creditUsagePercent: 5, onDemandCap: {val: '2000'}}), 'Pay as you go').text, '$20 cap');
  assert.equal(metric(grok({used: {val: 5}, monthlyLimit: {val: 10}, onDemandCap: {val: 1250}, billingPeriodEnd: '2026-09-30T00:00:00Z'}), 'Pay as you go').text, '$12.50 cap');
});

test('Doubao probes only the Coding Plan alias', () => {
  const app = load('doubao', {env: {ARK_API_KEY: 'ark'}, request: () => ({status: 200, bodyText: '{}',
    headers: {'x-ratelimit-remaining-requests': '90', 'x-ratelimit-limit-requests': '100'}})});
  assert.equal(metric(app.probe(), 'Requests').used, 10);
  assert.deepEqual(app.requests.map(req => JSON.parse(req.bodyText).model), ['ark-code-latest']);
  const failed = load('doubao', {env: {ARK_API_KEY: 'ark'}, request: () => response({}, 404)});
  assert.throws(failed.probe, /probe failed/);
  assert.equal(failed.requests.length, 1);
});

function copilot(body, options = {}) {
  const app = load('copilot', {env: {GH_TOKEN: 'ghp_test', ...options.env}, command: options.command, request: req => {
    if (req.url.endsWith('/copilot_internal/user')) return response(body);
    return response({}, 404);
  }});
  if (options.keychain) app.ctx.host.keychain.readGenericPassword = options.keychain;
  return app;
}
const tokenBilling = (premium) => ({copilot_plan: 'business', token_based_billing: true, quota_reset_date: '2026-10-01T00:00:00Z',
  quota_snapshots: {premium_interactions: {entitlement: 300, remaining: 300, percent_remaining: 100, credits_used: 0, overage_count: 4, ...premium}}});

test('Copilot hides a contradictory token-billed premium meter', () => {
  const result = copilot(tokenBilling({})).probe();
  assert.deepEqual(lines(result).map(line => [line.label, line.type, line.value]), [['Credits', 'text', 'Unavailable']]);
  for (const premium of [{overage_count: 0}, {credits_used: 3}, {credits_used: null}, {percent_remaining: 90}, {remaining: 299}]) {
    assert.equal(metric(copilot(tokenBilling(premium)).probe(), 'Credits').type, 'progress', JSON.stringify(premium));
  }
  const legacy = copilot({...tokenBilling({}), token_based_billing: false}).probe();
  assert.equal(metric(legacy, 'Credits').type, 'progress');
});

test('Copilot reports an ended subscription', () => {
  assert.throws(copilot({copilot_plan: 'individual', access_type_sku: 'subscription_ended'}).probe, /Copilot subscription ended/);
});

test('Copilot sends every GitHub API request to the configured GHE.com host', () => {
  const app = copilot({...tokenBilling({}), quota_snapshots: {}}, {env: {GH_HOST: 'https://OctoCorp.ghe.com/'}});
  app.probe();
  assert.ok(app.requests.length >= 2);
  for (const req of app.requests) assert.ok(req.url.startsWith('https://api.octocorp.ghe.com/'), req.url);
  const bare = copilot(tokenBilling({}), {env: {GH_HOST: 'octocorp'}});
  bare.probe();
  assert.equal(bare.requests[0].url, 'https://api.octocorp.ghe.com/copilot_internal/user');
  assert.throws(copilot(tokenBilling({}), {env: {GH_HOST: 'evil.example.com'}}).probe, /GH_HOST/);
});

test('Copilot reads the gh CLI credentials for the configured host', () => {
  const services = [], commands = [];
  const app = copilot(tokenBilling({}), {env: {GH_TOKEN: '', GH_HOST: 'octocorp.ghe.com'},
    keychain: service => { services.push(service); return null; },
    command: req => { commands.push(plain(req.args)); return {status: 0, stdout: 'gho_ghe\n', stderr: ''}; }});
  app.probe();
  assert.ok(services.includes('gh:octocorp.ghe.com'));
  assert.ok(!services.includes('gh:github.com'));
  assert.deepEqual(commands, [['auth', 'token', '--hostname', 'octocorp.ghe.com']]);
  assert.equal(app.requests[0].headers.Authorization, 'token gho_ghe');
  // The token is cached with its host so a later github.com refresh cannot reuse it.
  assert.equal(JSON.parse(app.files.get('/test/data/copilot/auth.json')).domain, 'octocorp.ghe.com');
});

test('Kimi discloses an unknown monthly pool instead of implying headroom', () => {
  const usage = {usage: {limit: 100, used: 20, remaining: 80, resetTime: '2026-09-10T00:00:00Z'}, limits: []};
  const app = load('kimi', {provider: {apiKey: 'key', settings: {cookieSource: 'off'}}, request: () => response(usage)});
  const note = metric(app.probe(), 'Total usage');
  assert.equal(note.value, 'Unavailable');
  assert.match(note.subtitle, /Total usage is unavailable/);
  const monthly = load('kimi', {provider: {apiKey: 'key', settings: {cookieSource: 'off'}}, request: () => response({...usage,
    usages: {limit_month_total: {used_ratio: 0.3, reset_time: '2026-10-01T00:00:00Z'}}})});
  assert.equal(metric(monthly.probe(), 'Total usage'), undefined);
});

test('Kiro shows every bonus grant and lets the active one drive the bonus bar', () => {
  const bonuses = [
    {displayName: 'Launch promo', currentUsage: 50, usageLimit: 50, status: 'EXHAUSTED', expiresAt: '2026-09-01T00:00:00Z'},
    {bonusCode: 'REFERRAL', currentUsageWithPrecision: 12.5, currentUsage: 12, usageLimitWithPrecision: 100.25, usageLimit: 100,
      status: 'ACTIVE', expiresAt: '2026-09-15T12:00:00Z'},
    {description: '  ', currentUsage: 0, usageLimit: 10, status: 'ACTIVE'},
  ];
  const app = load('kiro', {files: {'~/.aws/sso/cache/kiro-auth-token.json': JSON.stringify({accessToken: 'key',
    profileArn: 'arn:aws:codewhisperer:us-east-1:123456789012:profile/test'})},
  request: () => response({usageBreakdownList: [{resourceType: 'CREDIT', currentUsage: 10, usageLimit: 100, bonuses}]})});
  const result = app.probe();
  const bar = metric(result, 'Bonus Credits');
  assert.equal(bar.used, 12.5);
  assert.equal(bar.limit, 100.25);
  assert.equal(metric(result, 'Launch promo').value, '0 left');
  assert.match(metric(result, 'Launch promo').subtitle, /Expired$/);
  const referral = metric(result, 'REFERRAL');
  assert.equal(referral.value, '87.75 left');
  // 87.75 credits over the 10 days left before expiry.
  assert.equal(referral.subtitle, 'of 100.25 · Expires 2026-09-15 · ≈ 8.78 credits/day');
  assert.equal(metric(result, 'Bonus').subtitle, 'of 10');
});

function qoder(member, presentation) {
  return load('qoder', {provider: {cookieHeader: 'session=fixture'}, request: req => {
    if (req.url.endsWith('/big_model_credits')) return response(member);
    if (req.url === 'https://qoder.com/sash/api/v2/me/usage') return typeof presentation === 'function' ? presentation(req) : presentation;
    return response({}, 404);
  }});
}
const emptyMember = {totalQuota: {quotaSummary: {usedValue: 0, limitValue: 0, remainingValue: 0, unit: 'credits'}}, nextResetAt: '2026-10-01T00:00:00Z'};
const teams = {displayMode: 'qoder', qoderUsage: {userType: 'teams', usageType: 'credits', refreshAt: '2026-09-20T00:00:00Z',
  orgResourcePackage: {used: 250, cap: 1000, remaining: 750, available: true}}};

test('Qoder Teams members see the organization balance', () => {
  const app = qoder(emptyMember, response(teams));
  const result = app.probe();
  assert.equal(metric(result, 'Credits').used, 100);
  const balance = metric(result, 'Balance');
  assert.equal(balance.used, 25);
  assert.equal(balance.detail, '250/1000 credits used');
  assert.equal(balance.resetsAt, '2026-09-20T00:00:00.000Z');
  assert.equal(app.requests[1].timeoutMs, 3000);
  const exhausted = qoder(emptyMember, response({...teams, qoderUsage: {...teams.qoderUsage, refreshAt: undefined, expiresAt: '2026-09-25T00:00:00Z',
    isQuotaExceeded: true, orgResourcePackage: {used: 1000, cap: 1000}}})).probe();
  assert.equal(metric(exhausted, 'Balance').used, 100);
  assert.equal(metric(exhausted, 'Balance').resetsAt, '2026-09-25T00:00:00.000Z');
});

test('Qoder organization enrichment never hides the member result', () => {
  const memberOnly = lines => assert.deepEqual(lines.map(line => line.label), ['Credits']);
  for (const presentation of [response({}, 500), response('not json'), response({...teams, displayMode: 'other'}),
    response({...teams, qoderUsage: {...teams.qoderUsage, userType: 'personal'}}),
    response({...teams, qoderUsage: {...teams.qoderUsage, orgResourcePackage: {used: '250', cap: 1000}}}),
    () => { throw new Error('timeout'); }]) {
    memberOnly(lines(qoder(emptyMember, presentation).probe()));
  }
  const paid = qoder({totalQuota: {quotaSummary: {usedValue: 5, limitValue: 10}}}, response(teams));
  memberOnly(lines(paid.probe()));
  assert.equal(paid.requests.length, 1);
});

function bedrock(groups, files) {
  const calls = [];
  const app = load('aws-bedrock', {env: {AWS_ACCESS_KEY_ID: 'AKIDFIXTURE', AWS_SECRET_ACCESS_KEY: 'secret'}, files});
  app.ctx.host.crypto.sha256Hex = app.ctx.host.crypto.sha256;
  app.ctx.host.aws = {_costExplorerRaw(raw) {
    calls.push(JSON.parse(raw));
    return JSON.stringify({status: 200, bodyText: JSON.stringify({ResultsByTime: groups})});
  }};
  return {app, calls};
}
const day = (date, amount, service = 'Amazon Bedrock') => ({TimePeriod: {Start: date}, Groups: [{Keys: [service], Metrics: {UnblendedCost: {Amount: amount}}}]});

test('AWS Bedrock keeps measured zero-cost days in daily history', () => {
  const {app} = bedrock([day('2026-09-01', '0'), day('2026-09-02', '1.5'), day('2026-09-03', '-2'), day('2026-09-04', '3', 'Amazon EC2')]);
  const result = app.probe();
  assert.equal(metric(result, 'Month spend').value, '$1.50');
  assert.deepEqual(plain(app.ingested[0].daily), [{date: '2026-09-01', costUsd: 0}, {date: '2026-09-02', costUsd: 1.5}]);
});

test('AWS Bedrock reuses a Cost Explorer result for six hours', () => {
  const first = bedrock([day('2026-09-02', '1.5')]);
  first.app.probe();
  assert.equal(first.calls.length, 1);
  const cached = [...first.app.files].find(([name]) => name.endsWith('/cost-explorer-cache.json'));
  assert.ok(cached);
  assert.ok(!cached[1].includes('AKIDFIXTURE') && !cached[1].includes('secret'));

  const reused = bedrock([day('2026-09-02', '99')], Object.fromEntries([cached]));
  const result = reused.app.probe();
  assert.equal(reused.calls.length, 0);
  assert.equal(metric(result, 'Month spend').value, '$1.50');
  assert.equal(result.fetchedAt, new Date(NOW).toISOString());

  const stale = JSON.parse(cached[1]);
  stale.measuredAtMs -= 6 * 60 * 60 * 1000;
  const refreshed = bedrock([day('2026-09-02', '99')], {[cached[0]]: JSON.stringify(stale)});
  assert.equal(metric(refreshed.app.probe(), 'Month spend').value, '$99.00');
  assert.equal(refreshed.calls.length, 1);

  const otherKey = bedrock([day('2026-09-02', '7')], Object.fromEntries([cached]));
  otherKey.app.ctx.host.env.get = name => ({AWS_ACCESS_KEY_ID: 'AKIDOTHER', AWS_SECRET_ACCESS_KEY: 'secret'})[name] || null;
  assert.equal(metric(otherKey.app.probe(), 'Month spend').value, '$7.00');
});

test('AWS Bedrock does not cache a data-unavailable zero', () => {
  const app = load('aws-bedrock', {env: {AWS_ACCESS_KEY_ID: 'AKIDFIXTURE', AWS_SECRET_ACCESS_KEY: 'secret'}});
  app.ctx.host.aws = {_costExplorerRaw: () => JSON.stringify({status: 400, bodyText: JSON.stringify({__type: 'DataUnavailableException'})})};
  assert.equal(metric(app.probe(), 'Month spend').value, '$0.00');
  assert.ok(![...app.files.keys()].some(name => name.endsWith('/cost-explorer-cache.json')));
});
