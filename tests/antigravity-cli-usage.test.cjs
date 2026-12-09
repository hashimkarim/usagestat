const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const {providerHarness} = require('./provider-harness.cjs');

// Sanitized `agy usage --json` output captured from agy 1.5.27.
const fixture = fs.readFileSync(path.join(__dirname, 'fixtures/antigravity/agy-usage.json'), 'utf8');

function probe(reading) {
  const runs = [];
  const app = providerHarness('antigravity', {host: {agy: {usageJson() {
    runs.push(true);
    return JSON.stringify({outcome: 'exited', exitCode: 0, stdout: '', stderr: '', fetchedAt: '2026-12-09T15:52:16Z', cached: false, ...reading});
  }}}});
  return {app, runs, run: () => app.probe()};
}

function usage(buckets) {
  return JSON.stringify({status: 'SUCCESS', command: {name: 'usage', data: {groups: [{name: 'Group', buckets}]}}});
}

const rows = result => Array.from(result.lines, line => [line.label, line.used, line.resetsAt || null]);

test('Antigravity reads Gemini and third-party limits from agy usage --json', () => {
  const {app, runs, run} = probe({stdout: fixture});
  const result = run();
  assert.equal(result.source, 'cli');
  assert.equal(result.fetchedAt, '2026-12-09T15:52:16Z');
  assert.deepEqual(rows(result), [
    ['Gemini 5h', 25, '2026-12-09T20:52:16.000Z'],
    ['Gemini Weekly', 50, '2026-12-16T15:52:16.000Z'],
    ['Other 5h', 0, null],
    ['Other Weekly', 100, null],
  ]);
  assert.deepEqual(Array.from(result.lines, line => line.periodDurationMs), [18000000, 604800000, 18000000, 604800000]);
  assert.equal(runs.length, 1);
  // Never credentials, HTTP or local language-server access.
  assert.equal(app.calls.http.length, 0);
  assert.equal(app.calls.files.length, 0);
});

test('Antigravity orders Argon between Gemini and other limits', () => {
  const {run} = probe({stdout: usage([
    {id: '3p-weekly', window: 'weekly', remaining_fraction: 0.25},
    {id: 'gemini-argon-wtu-weekly', window: 'weekly', remaining_fraction: 0.75, reset_time: '2026-12-14T00:00:00Z'},
    {id: 'gemini-5h', window: '5h', remaining_fraction: 1},
  ])});
  assert.deepEqual(rows(run()), [['Gemini 5h', 0, null], ['Argon Weekly', 25, '2026-12-14T00:00:00.000Z'], ['Other Weekly', 75, null]]);
});

test('Antigravity skips disabled, unknown, malformed and mismatched-window buckets', () => {
  const {run} = probe({stdout: usage([
    {id: 'gemini-5h', window: '5h', remaining_fraction: 0.5},
    {id: 'gemini-weekly', window: 'weekly', remaining_fraction: 0, disabled: true},
    {id: 'future-weekly', window: 'weekly', remaining_fraction: 0.5},
    {id: '3p-5h', window: 'weekly', remaining_fraction: 0.5},
    {id: '3p-weekly', window: 'weekly', remaining_fraction: 1.5},
    {id: 'gemini-argon-wtu-weekly', window: 'weekly', remaining_fraction: 'unavailable'},
  ])});
  assert.deepEqual(rows(run()), [['Gemini 5h', 50, null]]);
});

test('Antigravity treats a missing, zero or epoch reset as no reset', () => {
  for (const reset_time of [undefined, '', 0, -1, '1970-01-01T00:00:00Z', 'not a date']) {
    const {run} = probe({stdout: usage([{id: 'gemini-5h', window: '5h', remaining_fraction: 0.5, reset_time}])});
    assert.equal(run().lines[0].resetsAt, undefined, String(reset_time));
  }
});

test('Antigravity asks the user to sign in when agy has no account', () => {
  const {run} = probe({exitCode: 1, stderr: 'Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.\n'});
  assert.throws(run, error => error.code === 'missing-auth' && error.message === 'Sign in to Antigravity (run `agy`) to see limits.');
});

test('Antigravity asks for an update when agy predates the usage command', () => {
  const {run} = probe({exitCode: 2, stderr: 'Error: unexpected argument "usage".\nPrompts are read only from -p/--print'});
  assert.throws(run, error => error === 'Update Antigravity to 1.5.22 or newer to see limits.');
});

test('Antigravity reports a missing CLI, a timeout and unusable output distinctly', () => {
  assert.throws(probe({outcome: 'not-installed'}).run, /Install the Antigravity CLI \(agy\) 1\.5\.22/);
  assert.throws(probe({outcome: 'timed-out'}).run, /^timed-out: /);
  for (const stdout of ['not JSON', JSON.stringify({status: 'ERROR', command: {name: 'usage'}})]) {
    assert.throws(probe({stdout}).run, /couldn't report usage/);
  }
  assert.throws(probe({stdout: JSON.stringify({status: 'SUCCESS', response: 'hello'})}).run, /^Update Antigravity/);
  assert.throws(probe({stdout: usage([])}).run, error => error.code === 'no-data');
});
