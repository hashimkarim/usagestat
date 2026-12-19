// Whose limit a reading shows, as a remote hub sees it. See specs/remote-hub.
const {test} = require('node:test');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const {providerHarness} = require('./provider-harness.cjs');

const response = (status, body) => ({status, headers: {}, bodyText: JSON.stringify(body)});
const sha = text => crypto.createHash('sha256').update(text).digest('hex');

function accountHost(provider) {
  const uses = [];
  return {uses, last: () => uses.at(-1), host: {
    // The same derivation as hub::account_key.
    key: parts => parts.length && parts.every(part => part.trim()) ? sha(['usagestat-account-v1', provider, ...parts].join('\0')) : null,
    use: (key, credential) => { assert.equal(typeof credential, 'string'); uses.push({key, credential}); },
  }};
}

const jwt = claims => ['e30', Buffer.from(JSON.stringify({'https://api.openai.com/auth': claims})).toString('base64url'), 'x'].join('.');
const codexUsage = {plan_type: 'plus', rate_limit: {primary_window: {used_percent: 25}},
  additional_rate_limits: ['Spark A', 'Spark B'].map(limit_name => ({limit_name, rate_limit: {primary_window: {used_percent: 1}, secondary_window: {used_percent: 2}}}))};

function codex(id, access = {chatgpt_account_id: 'workspace'}, http = () => response(200, codexUsage)) {
  const account = accountHost('codex');
  const auth = {tokens: {access_token: jwt(access), refresh_token: 'refresh', account_id: 'workspace', id_token: id && jwt(id)}, last_refresh: new Date().toISOString()};
  const harness = providerHarness('codex', {http, host: {account: account.host, codex: {
    readAuth: () => JSON.stringify({source: 'native', storage: 'file', profileKey: 'p', revision: 'r', auth}), writeAuth() {}}}});
  return {harness, account};
}

test('Codex names the user and workspace together, from one login', () => {
  const key = (...args) => { const {harness, account} = codex(...args); harness.probe(); return account.last().key; };
  const person = user => ({chatgpt_account_id: 'workspace', chatgpt_user_id: user});
  assert.match(key(person('a')), /^[0-9a-f]{64}$/);
  assert.equal(key(person('a')), key(person('a')));
  assert.notEqual(key(person('a')), key(person('b')));
  assert.equal(key({chatgpt_account_id: 'workspace'}), null, 'a workspace is shared by people with separate limits');
  assert.equal(key(undefined), null);
  assert.equal(key({chatgpt_account_id: 'other', chatgpt_user_id: 'a'}), null, 'an ID token for another workspace');
  assert.equal(key(person('a'), {chatgpt_account_id: 'other'}), null, 'an access token renewed for another workspace');
});

test('a failed Codex reading still names its account', () => {
  const {harness, account} = codex({chatgpt_account_id: 'workspace', chatgpt_user_id: 'a'}, undefined, () => response(500, {}));
  assert.throws(() => harness.probe());
  assert.match(account.last().key, /^[0-9a-f]{64}$/);
});

test('Codex windows with the same label keep separate names', () => {
  const {harness} = codex({chatgpt_account_id: 'workspace', chatgpt_user_id: 'a'});
  const ids = harness.probe().lines.filter(line => line.type === 'progress').map(line => line.id).filter(Boolean);
  assert.equal(ids.length, 4);
  assert.equal(new Set(ids).size, 4);
});

const claudeUsage = {five_hour: {utilization: 10, resets_at: '2026-08-01T15:00:00Z'}, seven_day: {utilization: 25, resets_at: '2026-08-05T12:00:00Z'}};
const claudeProfile = (account, organization) => ({account: {uuid: account}, organization: {uuid: organization, organization_type: 'claude_max'}});

function claude(profile, {files, token = 'token', usage = () => response(200, claudeUsage)} = {}) {
  const account = accountHost('claude');
  const credentials = JSON.stringify({claudeAiOauth: {accessToken: token, scopes: ['user:profile']}});
  const harness = providerHarness('claude', {files: {...files, '~/.claude/.credentials.json': credentials}, host: {account: account.host, crypto: {sha256: sha, sha256Hex: sha}},
    http: request => request.url.endsWith('/api/oauth/profile') ? (profile ? response(200, profile) : response(500, {})) : usage()});
  harness.ctx.app.pluginDataDir = '/plugin-data/claude';
  harness.ctx.sourceMode = 'oauth';
  return {harness, account, 
    // `old` moves the saved reading back an hour, so it no longer answers by itself.
    files: (old, except) => Object.fromEntries([...harness.files].map(([name, text]) =>
      [name, old ? text.replace(/"(usageFetchedAtMs|lastUsageFetchMs|accountRetryAtMs)": (\d+)/g, (_, name, at) => `"${name}": ${name === except ? at : at - 3600000}`) : text])),
    asked: () => harness.calls.http.filter(request => request.url.endsWith('/api/oauth/profile')).length};
}

test('Claude names the account and organization together, also from its cache', () => {
  const first = claude(claudeProfile('person', 'org-1'));
  first.harness.probe();
  const {key, credential} = first.account.last();
  assert.match(key, /^[0-9a-f]{64}$/);
  const stored = [...first.harness.files].filter(([name]) => !name.endsWith('.credentials.json')).map(([, text]) => text).join();
  assert.ok(!stored.includes('person') && !stored.includes('org-1'), 'IDs must not be stored');

  const cached = claude(null, {files: first.files(), usage: () => assert.fail('the cache should answer')});
  cached.harness.probe();
  assert.deepEqual(cached.account.last(), {key, credential});

  const other = claude(claudeProfile('person', 'org-2'), {token: 'other', files: first.files()});
  other.harness.probe();
  assert.match(other.account.last().key, /^[0-9a-f]{64}$/);
  assert.notEqual(other.account.last().key, key);
  assert.notEqual(other.account.last().credential, credential);
});

test('Claude keeps the account through a failed reading', () => {
  const first = claude(claudeProfile('person', 'org'));
  first.harness.probe();
  const later = claude(null, {files: first.files(true), usage: () => response(500, {})});
  try { later.harness.probe(); } catch (_) { /* the reading may fail; the account may not be lost */ }
  assert.ok(later.harness.calls.http.length > 0);
  assert.match(first.account.last().key, /^[0-9a-f]{64}$/);
  assert.equal(later.account.last().key, first.account.last().key);
});

test('a Claude identity that could not be read is asked for again', () => {
  const first = claude(null);
  first.harness.probe();
  assert.equal(first.account.last().key, null);
  // An outage must not add a request to every usage check.
  const soon = claude(null, {files: first.files(true, 'accountRetryAtMs')});
  soon.harness.probe();
  assert.deepEqual(soon.harness.calls.http.map(request => request.url.endsWith('/api/oauth/profile')), [false]);
  const later = claude(claudeProfile('person', 'org'), {files: first.files(true)});
  later.harness.probe();
  assert.equal(later.asked(), 1);
  assert.match(later.account.last().key, /^[0-9a-f]{64}$/);
});

test('a Claude profile without an organization gives no account', () => {
  const app = claude({account: {uuid: 'person'}});
  app.harness.probe();
  assert.equal(app.account.last().key, null);
});
