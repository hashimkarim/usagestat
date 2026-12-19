// Cost by project, local day and local hour, from the project-hours reports.
// Hours arrive in UTC; everything here is in the reader's time zone.
const UsageProjects = (() => {
  const RANGES = ['30', '91', '182', '364', 'all'];
  const SORTS = ['cost', 'used', 'name'];
  const DORMANT_DAYS = 60;
  const pad = n => String(n).padStart(2, '0');
  const localDay = date => `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
  // Day keys are plain calendar dates, so step them in UTC, free of DST.
  const dayMs = key => Date.parse(key + 'T00:00:00Z');
  const addDays = (key, n) => new Date(dayMs(key) + n * 86400000).toISOString().slice(0, 10);
  const daysBetween = (from, to) => Math.round((dayMs(to) - dayMs(from)) / 86400000);
  const weekday = key => (new Date(dayMs(key)).getUTCDay() + 6) % 7;
  const monday = key => addDays(key, -weekday(key));

  function entries(sources) {
    const out = [];
    for (const { id, rows } of sources) for (const row of rows) {
      const at = new Date(row.date);
      if (!Number.isFinite(+at)) continue;
      out.push({ source: id, project: row.project || 'unknown', model: row.model || 'unknown',
        day: localDay(at), hour: at.getHours(), cost: Number(row.costUsd) || 0,
        known: row.costKnown !== false, tokens: Number(row.totalTokens) || 0,
        last: Date.parse(row.lastActivity) || +at });
    }
    return out;
  }
  const empty = () => ({ cost: 0, tokens: 0, known: true, count: 0 });
  function add(sum, e) {
    sum.cost += e.cost; sum.tokens += e.tokens; sum.known &&= e.known; sum.count++;
    return sum;
  }
  const total = list => list.reduce(add, empty());
  // Days up to six months; whole Monday weeks beyond, and in every row strip
  // longer than 30 days. Weekly ranges start on a Monday so strips and totals agree.
  function period(list, range, today) {
    let start;
    if (range === '30') start = addDays(today, -29);
    else if (range === 'all') start = monday(list.reduce((min, e) => e.day < min ? e.day : min, today));
    else start = addDays(monday(today), 7 - Number(range));
    const slots = size => {
      const result = [];
      for (let day = start; day <= today; day = addDays(day, size)) {
        const end = addDays(day, size - 1);
        result.push({ start: day, end: end < today ? end : today });
      }
      return result;
    };
    const days = daysBetween(start, today) + 1;
    return { start, end: today, days, barDays: days > 190 ? 7 : 1, cellDays: range === '30' ? 1 : 7,
      bars: slots(days > 190 ? 7 : 1), cells: slots(range === '30' ? 1 : 7) };
  }
  const within = (list, slot) => list.filter(e => e.day >= slot.start && e.day <= slot.end);
  function bucket(list, span, size, count) {
    const sums = Array.from({ length: count }, empty);
    for (const e of list) {
      const i = Math.floor(daysBetween(span.start, e.day) / size);
      if (i >= 0 && i < count) add(sums[i], e);
    }
    return sums;
  }
  function status(lastDay, today) {
    const age = daysBetween(lastDay, today);
    return age < 7 ? 'week' : age <= DORMANT_DAYS ? 'quiet' : 'dormant';
  }
  // Quartiles of the amounts above zero: one huge week must not flatten the rest.
  function cuts(sums) {
    const values = sums.map(s => s.cost).filter(v => v > 0).sort((a, b) => a - b);
    return [.25, .5, .75].map(p => values.length ? values[Math.min(values.length - 1, Math.floor(p * values.length))] : 0);
  }
  const level = (cost, scale) => cost > 0 ? 1 + scale.filter(cut => cost > cut).length : 0;
  function view(list, { range = '182', now = new Date() } = {}) {
    const today = localDay(now);
    const past = list.filter(e => e.day <= today);
    const span = period(past, range, today);
    const week = { start: addDays(today, -6), end: today };
    const groups = new Map();
    for (const e of past) {
      if (!groups.has(e.project)) groups.set(e.project, []);
      groups.get(e.project).push(e);
    }
    const projects = [...groups].map(([name, all]) => {
      const current = within(all, span);
      const last = all.reduce((max, e) => Math.max(max, e.last), 0);
      return { name, entries: current, last, status: status(localDay(new Date(last)), today),
        sources: [...new Set(all.slice().sort((a, b) => b.last - a.last).map(e => e.source))],
        total: total(current), week: total(within(all, week)),
        cells: bucket(current, span, span.cellDays, span.cells.length) };
    });
    return { today, period: span, projects, cuts: cuts(projects.flatMap(p => p.cells)) };
  }
  function select(projects, { status = 'all', query = '', sort = 'cost' } = {}) {
    const text = query.trim().toLowerCase();
    const by = { cost: (a, b) => b.total.cost - a.total.cost || b.total.tokens - a.total.tokens,
      used: () => 0, name: (a, b) => a.name.localeCompare(b.name) }[sort];
    return projects.filter(p => (status === 'all' || p.status === status) && p.name.toLowerCase().includes(text))
      .sort((a, b) => by(a, b) || b.last - a.last || a.name.localeCompare(b.name));
  }
  function hours(list) {
    const sums = Array.from({ length: 24 }, empty);
    for (const e of list) add(sums[e.hour], e);
    return sums;
  }
  function grid(list) {
    const days = Array.from({ length: 7 }, () => []);
    for (const e of list) days[weekday(e.day)].push(e);
    return days.map(hours);
  }
  function split(list, field) {
    const map = new Map();
    for (const e of list) map.set(e[field], add(map.get(e[field]) || empty(), e));
    return [...map].map(([name, sum]) => ({ name, ...sum })).sort((a, b) => b.cost - a.cost || b.tokens - a.tokens);
  }
  return { RANGES, SORTS, DORMANT_DAYS, addDays, weekday, entries, total, within, bucket, cuts, level, view, select, hours, grid, split };
})();

if (typeof module !== 'undefined' && module.exports) module.exports = UsageProjects;
