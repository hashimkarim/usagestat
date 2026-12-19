// A zone far from UTC, so a UTC date and the reader's date differ.
process.env.TZ = 'America/New_York';
const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const projects = require('../src/dashboard-projects.js');
const settings = require('../src/dashboard-settings.js');
const trends = require('../src/dashboard-trends.js');

const row = (date, project, costUsd, extra = {}) => ({ date, project, model: 'm1', costUsd,
  costKnown: true, totalTokens: 10, lastActivity: date, ...extra });
const now = new Date('2026-12-19T18:00:00Z'); // Saturday, 13:00 local
const view = (rows, range = '30') => projects.view(projects.entries([{ id: 'claude', rows }]), { range, now });

test('UTC hours land on the local day, weekday and hour', () => {
  const v = view([row('2026-12-18T03:00:00Z', 'a', 2)]); // Thursday 22:00 local
  const [a] = v.projects;
  assert.equal(a.entries[0].day, '2026-12-17');
  assert.equal(projects.grid(a.entries)[3][22].cost, 2);
  assert.equal(v.period.cells[a.cells.findIndex(c => c.cost)].start, '2026-12-17');
});

test('cells, bars, hours and weekday grids all add up to the project total', () => {
  const rows = [];
  for (let day = 0; day < 500; day++) rows.push(row(new Date(now - day * 86400000 - (day % 24) * 3600000).toISOString(), 'a', 1));
  for (const range of projects.RANGES) {
    const v = view(rows, range), [a] = v.projects, p = v.period;
    const sum = list => list.reduce((n, s) => n + s.cost, 0);
    assert.equal(sum(a.cells), a.total.cost, range);
    assert.equal(sum(projects.bucket(a.entries, p, p.barDays, p.bars.length)), a.total.cost, range);
    assert.equal(sum(projects.grid(a.entries).flat()), a.total.cost, range);
    assert.equal(sum(projects.hours(a.entries)), a.total.cost, range);
    assert.equal(p.cells.at(-1).end, '2026-12-19');
  }
  assert.equal(view(rows, 'all').projects[0].total.cost, 500);
  assert.equal(view(rows, '182').period.cells.length, 26);
  assert.equal(view(rows, '364').period.cells.length, 52);
});

test('days stay whole across a daylight saving change', () => {
  const v = view([row('2026-11-01T05:00:00Z', 'a', 1), row('2026-11-01T06:00:00Z', 'a', 1), row('2026-11-02T04:00:00Z', 'a', 1)], '182');
  const hours = projects.hours(v.projects[0].entries);
  assert.equal(hours[1].cost, 2); // 01:00 happens twice that night
  assert.equal(hours[23].cost, 1);
  assert.deepEqual([...new Set(v.projects[0].entries.map(e => e.day))], ['2026-11-01']);
});

test('tools are merged by project, and status follows the last use', () => {
  const list = projects.entries([
    { id: 'claude', rows: [row('2026-12-13T17:00:00Z', 'a', 1), row('2026-12-12T17:00:00Z', 'b', 1)] },
    { id: 'codex', rows: [row('2026-12-01T17:00:00Z', 'a', 4), row('2026-10-20T17:00:00Z', 'c', 1), row('2026-10-19T17:00:00Z', 'd', 1)] }]);
  const v = projects.view(list, { range: '182', now });
  const by = Object.fromEntries(v.projects.map(p => [p.name, p]));
  assert.deepEqual(by.a.sources, ['claude', 'codex']);
  assert.equal(by.a.total.cost, 5);
  assert.equal(by.a.week.cost, 1);
  assert.deepEqual(['a', 'b', 'c', 'd'].map(n => by[n].status), ['week', 'quiet', 'quiet', 'dormant']);
  assert.deepEqual(projects.select(v.projects, { sort: 'used' }).map(p => p.name), ['a', 'b', 'c', 'd']);
  assert.deepEqual(projects.select(v.projects, { status: 'dormant' }).map(p => p.name), ['d']);
  assert.deepEqual(projects.select(v.projects, { query: ' A ' }).map(p => p.name), ['a']);
});

test('an unknown price marks the sum as incomplete instead of free', () => {
  const v = view([row('2026-12-18T17:00:00Z', 'a', 0, { costKnown: false }), row('2026-12-17T17:00:00Z', 'a', 3)]);
  const [a] = v.projects;
  assert.equal(a.total.known, false);
  assert.equal(a.total.cost, 3);
  const unpriced = a.cells.at(-2);
  assert.deepEqual([unpriced.cost, unpriced.known, unpriced.count], [0, false, 1]);
});

function dashboard(reports, prefs = {}) {
  const html = fs.readFileSync(require.resolve('../src/dashboard.html'), 'utf8');
  const script = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)][0][1].replace(/load\(\);\s*$/, '');
  const elements = new Map(), requests = [];
  const element = id => {
    if (!elements.has(id)) elements.set(id, { id, style: {}, dataset: {}, innerHTML: '', querySelector: () => null,
      querySelectorAll: () => [], contains: () => false, addEventListener() {}, classList: { toggle() {} } });
    return elements.get(id);
  };
  const context = vm.createContext({ UsageDashboardSettings: settings, UsageTrends: trends, UsageProjects: projects,
    setInterval: () => 0, clearInterval() {}, matchMedia: () => ({ matches: false }),
    localStorage: { getItem: () => JSON.stringify(prefs), setItem() {} }, window: { addEventListener() {} },
    document: { documentElement: { dataset: {}, style: { setProperty() {} } }, getElementById: element, querySelectorAll: () => [] },
    fetch: async url => {
      requests.push(url);
      const body = reports[url.split('/')[3]];
      return { ok: !!body, text: async () => JSON.stringify(body) };
    } });
  vm.runInContext(script, context);
  vm.runInContext('S.providers=[{id:"claude",name:"Claude"},{id:"codex",name:"Codex"},{id:"cursor",name:"Cursor"}];S.active="projects";', context);
  return { run: code => vm.runInContext(code, context), panel: () => element('panel-projects').innerHTML, requests };
}
const recent = (hoursAgo, project, cost, extra) => row(new Date(Math.floor(Date.now() / 3600000 - hoursAgo) * 3600000).toISOString(), project, cost, extra);

test('the page lists every tool with logs, and names the one that failed', async () => {
  const ui = dashboard({ claude: { projectHours: [recent(1, '<b>site</b>', 12.5), recent(2, 'other', 0, { costKnown: false })] } });
  await ui.run('refreshProjects()');
  assert.deepEqual(ui.requests, ['/v1/local-usage/claude/project-hours', '/v1/local-usage/codex/project-hours']);
  assert.match(ui.panel(), /&lt;b&gt;site&lt;\/b&gt;/);
  assert.doesNotMatch(ui.panel(), /<b>site/);
  assert.match(ui.panel(), /\$12\.50/);
  assert.match(ui.panel(), /Unpriced/);
  assert.match(ui.panel(), /Could not read Codex/);
});

test('a saved daily fallback is an error, and the last good reading stays', async () => {
  const reports = { claude: { projectHours: [recent(1, 'site', 1)] }, codex: { projectHours: [] } };
  const ui = dashboard(reports);
  await ui.run('refreshProjects()');
  reports.claude = { daily: [] };
  await ui.run('refreshProjects()');
  assert.match(ui.panel(), /Could not read Claude/);
  assert.match(ui.panel(), /site/);
});

test('a period picked in a project shows that day hour by hour', async () => {
  const ui = dashboard({ claude: { projectHours: [recent(1, 'site', 1)] }, codex: { projectHours: [] } }, { projects: { range: '30' } });
  await ui.run('refreshProjects()');
  ui.run('S.projectsUi.open="site";S.projectsUi.picked["site"]=projectsModel().period.bars.findLastIndex((b,i)=>UsageProjects.within(projectsModel().projects[0].entries,b).length);drawProjects()');
  assert.match(ui.panel(), /By hour/);
  assert.match(ui.panel(), /Whole period/);
});

test('range and sort are remembered, and unsupported values are dropped', () => {
  assert.deepEqual(settings.normalize({ projects: { range: '30', sort: 'used', token: 'secret' } }).projects, { range: '30', sort: 'used' });
  assert.equal(settings.normalize({ projects: [] }).projects, undefined);
  const ui = dashboard({}, { projects: { range: 'nope', sort: 'nope' } });
  assert.deepEqual(JSON.parse(ui.run('JSON.stringify(projectsOptions())')), { range: '182', sort: 'cost' });
});
