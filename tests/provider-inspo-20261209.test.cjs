const {test} = require('node:test');
const assert = require('node:assert/strict');
const {load, metric, response} = require('./provider-sync-harness.cjs');

// Morse: a key limit is a spend meter; the account balance is only a detail.
const morse = (body, status = 200) => load('morse', {provider: {apiKey: 'fixture'}, request: req => {
  assert.equal(req.url, 'https://inference.trymorse.ai/v1/key');
  assert.equal(req.headers.Authorization, 'Bearer fixture');
  return response(body, status);
}});

test('Morse meters key spend against its limit and keeps the balance as a detail', async () => {
  const result = await morse({account: {balance_micros: 12500000},
    spend_limit: {limit_micros: 20000000, spent_micros: 5000000, reset: 'monthly', resets_at: '2026-10-01T00:00:00Z'},
    spend_remaining: {micros: 15000000}}).probe();
  const limit = metric(result, 'Key limit');
  assert.equal(limit.used, 25);
  assert.equal(limit.resetsAt, '2026-10-01T00:00:00.000Z');
  assert.equal(metric(result, 'Balance').value, '$12.50');
  assert.equal(metric(result, 'Remaining').value, '$15.00');
  assert.equal(metric(result, 'Limit').value, '$20.00');
});

test('Morse without a key limit reports the balance and no quota meter', async () => {
  const result = await morse({account: {balance_micros: -250000}}).probe();
  assert.equal(metric(result, 'Balance').value, '$-0.25');
  assert.ok(result.lines.every(line => line.type !== 'progress'));
});

test('Morse rejects empty or malformed keys and expired credentials instead of reporting zero', async () => {
  await assert.rejects(morse({}).probe);
  await assert.rejects(morse({spend_limit: {limit_micros: 1.5, spent_micros: 0}, spend_remaining: {micros: 0}}).probe);
  await assert.rejects(morse({}, 401).probe, error => error.code === 'missing-auth');
});

// Nous: Hermes usage gauges replace the legacy credit meter when present.
test('Nous reads day, week and month gauges and keeps top-tier allowances separate', async () => {
  const app = load('nous', {provider: {apiKey: 'fixture'}, request: () => response({
    subscription: {plan: 'Plus', monthly_credits: 0, credits_remaining: 0},
    usage_window: {gauges: [
      {id: 'day', scope: 'all', used_bp: 1250, resets_at_ms: Date.parse('2026-09-06T00:00:00Z')},
      {id: 'week', scope: 'all', used_bp: 4000},
      {id: 'month', scope: 'all', used_bp: 7000},
      {id: 'top_tier', scope: 'top_tier', used_bp: 9000},
      {id: 'day', scope: 'all', used_bp: 9999},
      {id: 'bogus', scope: 'other', used_bp: 1},
    ]}})});
  const result = await app.probe();
  assert.equal(metric(result, 'Daily').used, 12.5);
  assert.equal(metric(result, 'Daily').periodDurationMs, 86400000);
  assert.equal(metric(result, 'Weekly').used, 40);
  assert.equal(metric(result, 'Monthly').used, 70);
  assert.equal(metric(result, 'Large models (monthly)').used, 90);
  assert.equal(metric(result, 'Monthly credits'), undefined);
  assert.equal(metric(result, 'Subscription credits'), undefined, 'A zero legacy grant is not an exhausted balance');
});

// Google Developer: several applied grants add up; unclaimed ones do not hide them.
test('Google Developer sums applied credit grants and ignores unclaimed or expired ones', async () => {
  const benefit = (billing, expires) => {
    const offer = []; offer[6] = billing; if (expires) offer[1] = expires;
    const value = []; value[0] = 19; value[9] = offer; return value;
  };
  const benefits = [
    benefit([['USD', 10], ['USD', 7], 'billingAccounts/one']),
    benefit([['USD', 30], ['USD', 3], 'billingAccounts/two']),
    benefit([['USD', 50]]),
    benefit([['USD', 100], ['USD', 100], 'billingAccounts/old'], [Date.parse('2020-01-01T00:00:00Z') / 1000]),
  ];
  const app = load('googledeveloper', {provider: {cookieHeader: 'session=fixture'}, cookieSessionAvailable: true, cookieSessionRequest: req => {
    if (req.method === 'GET') return response('<script>var WIZ_global_data={"SNlM0e":"csrf-fixture","oPEP7c":"fixture@example.test"};</script>');
    return response(JSON.stringify([['wrb.fr', 'Ro0AYc', JSON.stringify([benefits])]]));
  }});
  const result = await app.probe();
  assert.equal(metric(result, 'Credits').used, 75);
  assert.equal(metric(result, 'Balance').value, 'USD 10.00');
  assert.equal(metric(result, 'Billing account').value, 'one, two');
});

// muse.ai: a signed-out page is an expired session, not an action to rediscover.
test('muse.ai treats a loggedOut prelude as an expired session without chunk discovery', async () => {
  const app = load('museai', {provider: {cookieHeader: 'session=fixture'}, request: req => {
    assert.equal(req.method, 'GET');
    return response('<script>self.__next_f.push([1,"{\\"prelude\\":{\\"user\\":{\\"kind\\":\\"loggedOut\\"}}}"])</script>');
  }});
  await assert.rejects(app.probe, error => error.code === 'missing-auth');
  assert.equal(app.requests.length, 1);
});

// Gemini Apps: the default profile may be denied, so later /u/N accounts are tried.
const geminiUsage = {getUsageInfo: {pools: [{poolType: 'GXU_FIVE_HOURLY', percentageUsed: 0.4}, {poolType: 'GXU_WEEKLY', percentageUsed: 0.1}]}};
const denied = [{data: {viewer: {if_can_see_usage_limits: null}},
  errors: [{path: ['viewer', 'if_can_see_usage_limits'], extensions: {status: {code: 7}}}]}];
function gemini(reply) {
  return load('gemini-apps', {provider: {cookieHeader: '__Secure-1PSID=fixture'}, cookieSessionAvailable: true,
    cookieSessionRequest: req => reply(new URL(req.url))});
}

test('Gemini Apps walks signed-in accounts past a denied default and reads nested usage limits', async () => {
  const app = gemini(url => {
    assert.equal(JSON.parse(url.searchParams.get('variables')).includeUsageLimits, true);
    return url.pathname.startsWith('/u/1/')
      ? response([{data: {viewer: {if_can_see_usage_limits: {rpcs: geminiUsage}}}}]) : response(denied);
  });
  const result = await app.probe();
  assert.equal(metric(result, 'Current').used, 40);
  assert.equal(metric(result, 'Weekly').used, 10);
  assert.deepEqual(app.requests.map(req => new URL(req.url).pathname.split('/_/')[0]), ['', '/u/1']);
});

test('Gemini Apps separates a sign-in redirect from Google browser verification', async () => {
  const redirect = location => ({status: 302, bodyText: '', headers: {location}});
  const signIn = gemini(() => redirect('https://accounts.google.com/ServiceLogin'));
  await assert.rejects(signIn.probe, error => error.code === 'missing-auth');
  assert.equal(signIn.requests.length, 1);
  const sorry = gemini(() => redirect('https://www.google.com/sorry/index?continue=x'));
  await assert.rejects(sorry.probe, error => error.code === 'failed' && /browser verification/.test(error.message));
  const allDenied = gemini(() => response(denied));
  await assert.rejects(allDenied.probe, error => error.code === 'missing-auth');
  assert.equal(allDenied.requests.length, 4);
});
