const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {spawnSync} = require('node:child_process');

const binary = process.env.USAGESTAT_TEST_CLI || path.resolve(__dirname, '../target/debug/usagestat');

// Pairing itself is tested with running daemons in crates/usagestat-daemon/tests/hub.test.cjs.
test('hub commands work without a daemon and keep access until it is withdrawn', {skip: process.platform === 'win32'}, t => {
  assert.ok(fs.existsSync(binary), 'Build usagestat-cli before running hub tests');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'usagestat-hub-cli-'));
  t.after(() => fs.rmSync(dir, {recursive: true, force: true}));
  const run = (args, input = '') => spawnSync(binary, ['hub', ...args], {encoding: 'utf8', input,
    env: {PATH: process.env.PATH, HOME: dir, USAGESTAT_CONFIG_DIR: path.join(dir, 'config'), USAGESTAT_DATA_DIR: path.join(dir, 'data')}});
  const file = path.join(dir, 'config/hub-clients.json');

  // Nothing is created for a hub that could not answer.
  const pair = run(['pair']);
  assert.notEqual(pair.status, 0);
  assert.equal(pair.stdout, '');
  assert.ok(!fs.existsSync(file) && !fs.existsSync(path.join(dir, 'config/hub-certificate.json')));
  assert.notEqual(run(['pair', '--name', 'My Laptop']).status, 0);
  assert.match(run(['list']).stdout, /No computer is paired/);

  const peer = (name, access) => ({id: name.padEnd(32, '0'), name, kind: 'backend', access, addedAt: '2026-12-20T12:00:00Z', tokenHash: '0'.repeat(64)});
  fs.mkdirSync(path.join(dir, 'config'), {recursive: true});
  fs.writeFileSync(file, JSON.stringify({peers: [peer('a1', ['read']), peer('b2', ['read', 'report'])]}));
  assert.match(run(['list']).stdout, /^a1\tviews\t.*\nb2\tsends and views\t/);
  assert.equal(run(['remove', 'a1']).status, 0);
  assert.notEqual(run(['remove', 'a1']).status, 0);
  assert.deepEqual(JSON.parse(fs.readFileSync(file, 'utf8')).peers.map(p => p.name), ['b2']);
  assert.equal(fs.statSync(file).mode & 0o777, 0o600);
  assert.match(run(['status']).stdout, /is a hub. Paired computers: 1[^]*daemon is not running/);

  // A wrong paste is refused at once and never repeated.
  const wrong = run(['join'], 'my-secret-paste\n');
  assert.notEqual(wrong.status, 0);
  assert.match(wrong.stderr, /not a complete pairing code/);
  assert.ok(!wrong.stderr.includes('my-secret-paste'));
  assert.match(run(['leave']).stdout, /has not joined/);
});
