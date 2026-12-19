const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {spawnSync} = require('node:child_process');

const binary = process.env.USAGESTAT_TEST_CLI || path.resolve(__dirname, '../target/debug/usagestat');

test('hub tokens are shown once, kept as hashes and can be withdrawn', {skip: process.platform === 'win32'}, t => {
  assert.ok(fs.existsSync(binary), 'Build usagestat-cli before running hub tests');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'usagestat-hub-cli-'));
  t.after(() => fs.rmSync(dir, {recursive: true, force: true}));
  const run = (...args) => spawnSync(binary, ['hub', 'token', ...args], {encoding: 'utf8',
    env: {PATH: process.env.PATH, HOME: dir, USAGESTAT_CONFIG_DIR: path.join(dir, 'config'), USAGESTAT_DATA_DIR: path.join(dir, 'data')}});
  const added = run('add', 'laptop', '--role', 'read');
  assert.equal(added.status, 0, added.stderr);
  // Only the token is on stdout, so it can be piped into a file.
  const token = added.stdout.trim();
  assert.match(token, /^[0-9a-f]{64}$/);
  const file = path.join(dir, 'config/hub-clients.json');
  assert.ok(!fs.readFileSync(file, 'utf8').includes(token));
  assert.equal(fs.statSync(file).mode & 0o777, 0o600);
  assert.match(run('list').stdout, /^laptop\tread\t/);
  assert.ok(!run('list').stdout.includes(token));
  assert.notEqual(run('add', 'laptop', '--role', 'report').status, 0);
  assert.notEqual(run('add', 'hub', '--role', 'report').status, 0);
  assert.equal(run('remove', 'laptop').status, 0);
  assert.notEqual(run('remove', 'laptop').status, 0);
  assert.match(run('list').stdout, /The hub is off/);
});
