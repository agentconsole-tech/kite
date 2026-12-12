#!/usr/bin/env node
// Regenerates the third-party license list shown in Settings → Licenses
// (src/data/third-party-licenses.json) and THIRD_PARTY_NOTICES.md.
//
// Sources:
//   - npm:   `pnpm licenses list --prod --json` (production deps of app/)
//   - cargo: `cargo metadata` for src-tauri, all features and all platforms,
//            following normal + build edges from the `app` crate (no dev-deps).
//            Path/workspace crates are Kite's own code and are skipped.
//
// Run from app/:  pnpm licenses:gen

import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const APP = join(dirname(fileURLToPath(import.meta.url)), '..');
const TAURI = join(APP, 'src-tauri');
const run = (cmd, args, cwd) =>
  execFileSync(cmd, args, { cwd, encoding: 'utf8', maxBuffer: 256 * 1024 * 1024, stdio: ['ignore', 'pipe', 'inherit'] });

// Packages whose manifest has no `license` field; checked by hand against the
// license file they ship. Keyed by `name@version` so an upgrade forces a recheck.
const OVERRIDES = {
  'khroma@2.1.0': 'MIT', // package.json omits it; ships an MIT `license` file
};

// ---- npm -------------------------------------------------------------------
const npm = [];
const npmJson = JSON.parse(run('pnpm', ['licenses', 'list', '--prod', '--json'], APP));
for (const [license, pkgs] of Object.entries(npmJson)) {
  for (const p of pkgs) {
    for (const version of p.versions) {
      npm.push({ name: p.name, version, license: OVERRIDES[`${p.name}@${version}`] || p.license || license || 'Unknown', ecosystem: 'npm' });
    }
  }
}

// ---- cargo -----------------------------------------------------------------
const meta = JSON.parse(run('cargo', ['metadata', '--format-version', '1', '--all-features', '--locked'], TAURI));
const byId = new Map(meta.packages.map((p) => [p.id, p]));
const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
const seen = new Set();
const stack = [meta.resolve.root];
while (stack.length) {
  const id = stack.pop();
  if (seen.has(id)) continue;
  seen.add(id);
  for (const dep of nodes.get(id)?.deps ?? []) {
    if (dep.dep_kinds.some((k) => k.kind !== 'dev')) stack.push(dep.pkg);
  }
}
const cargo = [];
for (const id of seen) {
  const p = byId.get(id);
  if (!p || p.source == null) continue; // our own path crates
  cargo.push({ name: p.name, version: p.version, license: OVERRIDES[`${p.name}@${p.version}`] || normalize(p.license) || 'Unknown', ecosystem: 'cargo' });
}

function normalize(l) {
  // Older crates use `MIT/Apache-2.0`; SPDX spells that `MIT OR Apache-2.0`.
  return l ? l.replace(/\s*\/\s*/g, ' OR ') : l;
}

// ---- merge + write ---------------------------------------------------------
const seenKey = new Set();
const entries = [...cargo, ...npm]
  .filter((e) => {
    const k = `${e.ecosystem}:${e.name}@${e.version}`;
    if (seenKey.has(k)) return false;
    seenKey.add(k);
    return true;
  })
  .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));

writeFileSync(join(APP, 'src/data/third-party-licenses.json'), JSON.stringify(entries, null, 2) + '\n');

const SUMMARY = {
  MIT: `Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files, to deal in the Software
without restriction, including without limitation the rights to use, copy,
modify, merge, publish, distribute, sublicense, and/or sell copies of the
Software, subject to including the above copyright notice in all copies or
substantial portions of the Software. THE SOFTWARE IS PROVIDED "AS IS",
WITHOUT WARRANTY OF ANY KIND.`,
  'Apache-2.0': `Licensed under the Apache License, Version 2.0. You may obtain a copy at
http://www.apache.org/licenses/LICENSE-2.0. Distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND.`,
  ISC: `Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided the above copyright
notice and this permission notice appear in all copies. THE SOFTWARE IS
PROVIDED "AS IS".`,
  'BSD-3-Clause': `Redistribution and use in source and binary forms, with or without
modification, are permitted provided the copyright notice, conditions list,
and disclaimer are retained, and the project/contributor names are not used
to endorse derived products without permission.`,
  'MPL-2.0': `Licensed under the Mozilla Public License 2.0. Source for this component
(unmodified by Kite) is available at its upstream repository; MPL-2.0 is a
file-level copyleft license and does not extend to code that merely links
against or depends on it.`,
  Unlicense: `This software is released into the public domain. No restrictions.`,
  'CC0-1.0': `Dedicated to the public domain via Creative Commons CC0 1.0.`,
  '0BSD': `Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted.`,
};

const groups = new Map();
for (const e of entries) {
  if (!groups.has(e.license)) groups.set(e.license, []);
  groups.get(e.license).push(`${e.name}@${e.version}`);
}
const sorted = [...groups].sort((a, b) => b[1].length - a[1].length || a[0].localeCompare(b[0]));

let md = `# Third-Party Notices

Kite is open-source software, licensed under the Apache License, Version 2.0
(see \`LICENSE\` and \`NOTICE\` at the repository root). It uses the open-source
packages listed below, each under its own license. Their copyright notices are
reproduced here as those licenses require.

Generated by \`app/scripts/gen-licenses.mjs\` (\`pnpm licenses:gen\` in \`app/\`) from
\`app/\`'s production npm dependencies (\`pnpm licenses list --prod\`) and its Rust
dependency graph (\`cargo metadata\`). Do not edit by hand.

**${entries.length} packages total.**

---
`;
for (const [license, names] of sorted) {
  md += `\n## ${license} (${names.length})\n\n`;
  if (SUMMARY[license]) md += SUMMARY[license].replace(/^/, '> ') + '\n\n';
  md += names.join(', ') + '\n';
}
md += `
---

## Bundled applications

### Kite Code — a fork of Lapce

\`Kite Code.app\`, bundled inside Kite, is derived from Lapce 0.4.6
(https://github.com/lapce/lapce), Copyright the Lapce contributors, licensed
under the Apache License, Version 2.0. The full license text and the fork's
source are in \`library/editor/LICENSE\` and \`library/editor/\`.

Kite Code also bundles the Codicons icon set (CC-BY-4.0, Microsoft) and
tree-sitter grammars, each under its own upstream license.
`;
writeFileSync(join(APP, 'THIRD_PARTY_NOTICES.md'), md);

console.log(`Wrote ${entries.length} entries (${npm.length} npm, ${cargo.length} cargo).`);
