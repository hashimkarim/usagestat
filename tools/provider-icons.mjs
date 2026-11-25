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
let count = 0;
for (const id of fs.readdirSync(plugins).sort()) {
  const dir = path.join(plugins, id);
  if (!fs.existsSync(path.join(dir, 'plugin.json'))) continue;
  const manifest = JSON.parse(fs.readFileSync(path.join(dir, 'plugin.json'), 'utf8'));
  // Explicit, provider-owned icon mappings take precedence over shared defaults.
  if (manifest.icon && manifest.icon !== 'icon.svg') continue;
  const mono = resolveProviderIcon(aliases[id] || id);
  if (!mono) continue;
  for (const [name, icon] of [['icon.svg', mono], ['icon-color.svg', resolveProviderIcon(aliases[id] || id, {style: 'color'})]]) {
    const bytes = fs.readFileSync(path.join(plugins, '_provider-icons', icon.file));
    const target = path.join(dir, name);
    if (check) {
      if (!fs.existsSync(target) || !bytes.equals(fs.readFileSync(target))) throw new Error(`Outdated icon: ${id}/${name}`);
    } else fs.writeFileSync(target, bytes);
  }
  count++;
}
console.log(`${check ? 'Checked' : 'Updated'} ${count} providers from @agenticdriver/provider-icons ${version}`);
