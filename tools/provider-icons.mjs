#!/usr/bin/env node
// Materialize the pinned catalogue into the existing native/bar icon contract.
import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import {resolveProviderIcon} from '../plugins/_provider-icons/index.js';

const plugins = fileURLToPath(new URL('../plugins/', import.meta.url));
// Provider IDs whose mark has another name. The daemon reads the same table
// so a downloaded icon library reaches these providers too.
const aliases = JSON.parse(fs.readFileSync(new URL('../crates/usagestat-daemon/src/provider-icon-aliases.json', import.meta.url), 'utf8'));
const check = process.argv.includes('--check');
const {version} = JSON.parse(fs.readFileSync(new URL('../plugins/_provider-icons/package.json', import.meta.url), 'utf8'));
// Mirrors single_colour in crates/usagestat-daemon/src/icon_catalog.rs.
function singleNeutralInk(svg) {
  const paints = new Set();
  for (const match of svg.matchAll(/(?:fill|stroke|stop-color)(?:="([^"]*)"|:([^;"}']*))/g)) {
    const value = (match[1] ?? match[2]).trim().toLowerCase();
    if (value.startsWith('url(')) return false;
    if (!['', 'none', 'transparent'].includes(value)) paints.add(value);
  }
  if (paints.size === 0) return true;
  if (paints.size > 1) return false;
  const [paint] = paints;
  if (['currentcolor', 'black', 'white', 'gray', 'grey'].includes(paint)) return true;
  const hex = paint.replace(/^#/, '');
  const digits = hex.length === 3 || hex.length === 4 ? [...hex.slice(0, 3)].map(c => parseInt(c, 16) * 17)
    : hex.length === 6 || hex.length === 8 ? [0, 2, 4].map(i => parseInt(hex.slice(i, i + 2), 16)) : [];
  return digits.length === 3 && digits.every(Number.isFinite) && Math.max(...digits) - Math.min(...digits) <= 24;
}
let count = 0;
for (const id of fs.readdirSync(plugins).sort()) {
  const dir = path.join(plugins, id);
  if (!fs.existsSync(path.join(dir, 'plugin.json'))) continue;
  const manifest = JSON.parse(fs.readFileSync(path.join(dir, 'plugin.json'), 'utf8'));
  // Explicit, provider-owned icon mappings take precedence over shared defaults.
  if (manifest.icon && manifest.icon !== 'icon.svg') continue;
  const mono = resolveProviderIcon(aliases[id] || id);
  if (!mono) continue;
  // Colour artwork painted in one neutral ink adds nothing and can vanish on
  // one theme; the daemon serves the monochrome mark instead, and so do we.
  let color = resolveProviderIcon(aliases[id] || id, {style: 'color'});
  if (singleNeutralInk(fs.readFileSync(path.join(plugins, '_provider-icons', color.file), 'utf8'))) color = mono;
  for (const [name, icon] of [['icon.svg', mono], ['icon-color.svg', color]]) {
    const bytes = fs.readFileSync(path.join(plugins, '_provider-icons', icon.file));
    const target = path.join(dir, name);
    if (check) {
      if (!fs.existsSync(target) || !bytes.equals(fs.readFileSync(target))) throw new Error(`Outdated icon: ${id}/${name}`);
    } else fs.writeFileSync(target, bytes);
  }
  count++;
}
console.log(`${check ? 'Checked' : 'Updated'} ${count} providers from @agenticdriver/provider-icons ${version}`);
