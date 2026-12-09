const {test} = require('node:test');
const assert = require('node:assert/strict');
const {providerHarness} = require('./provider-harness.cjs');
const json = body => ({status: 200, bodyText: JSON.stringify(body)});
const quota = {userStatus: {planStatus: {dailyQuotaRemainingPercent: 80, weeklyQuotaRemainingPercent: 60, planInfo: {planName: 'Fixture'}}}};
for (const platform of ['linux', 'macos', 'windows']) {
  test(`${platform}: Devin native CLI roots, explicit files and IDE accounts are isolated`, () => {
    const h = providerHarness('devin', {platform, http: () => json(quota)});
    const credentials = platform === 'windows' ? h.ctx.host.fs.localAppDataPath('devin/credentials.toml') : '~/.local/share/devin/credentials.toml';
    h.files.set(h.normalize(credentials), 'windsurf_api_key = "synthetic-cli"');
    assert.deepEqual(Array.from(h.probe().lines, x => x.used), [20, 40]);
    h.databases.set(h.normalize(h.ctx.host.fs.appSupportPath('Devin/User/globalStorage/state.vscdb')), [{value: '{"apiKey":"synthetic-ide"}'}]);
    const before = h.calls.http.length;
    assert.throws(() => h.probe(), e => /Multiple Devin accounts/.test(e.message));
    assert.equal(h.calls.http.length, before);
    h.ctx.provider.settings = {ideVariant: 'devin'};
    assert.deepEqual(Array.from(h.probe().lines, x => x.used), [20, 40]);
    assert.equal(JSON.parse(h.calls.http.at(-1).bodyText).metadata.apiKey, 'synthetic-ide');
    h.ctx.provider.settings = {credentialsPath: h.home + '/missing 使用.toml'};
    assert.throws(() => h.probe(), e => /login/.test(String(e)));
    assert.equal(h.calls.http.length, before + 1);
    // A malformed selected file cannot fall through to the other IDE account.
    h.files.set(h.normalize(h.ctx.provider.settings.credentialsPath), 'garbage');
    assert.throws(() => h.probe(), e => e.code === 'credential-malformed');
    h.ctx.provider.settings = {authSource: 'cli'};
    h.ctx.host.http.request = request => { h.calls.http.push(request); return {status: 401, bodyText: '{}'}; };
    const queries = h.calls.sqlite.length;
    assert.throws(() => h.probe(), e => /login/.test(String(e)));
    assert.equal(h.calls.sqlite.length, queries);
    if (platform === 'windows') assert(!h.calls.files.some(p => p.includes('.local')));
  });

  test(`${platform}: Perplexity cache reader reports its actual platform limitation`, () => {
    const h = providerHarness('perplexity', {platform, settings: {cacheDbPath: 'selected-cache.db'}});
    if (platform === 'macos') {
      assert.throws(() => h.probe(), e => /Not logged in/.test(String(e)));
      assert.deepEqual(h.calls.files, [h.normalize('selected-cache.db')]);
    } else {
      assert.throws(() => h.probe(), e => e.code === 'unsupported' && /CFNetwork/.test(e.message));
      assert.equal(h.calls.files.length, 0);
    }
    assert.equal(h.calls.http.length, 0);
  });
}
