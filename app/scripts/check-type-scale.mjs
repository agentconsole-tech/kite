// Type scale floor (part of `pnpm lint`). Kite's scale, in px:
//   10  badges, counters, keyboard hints, tiny tags (the floor; never smaller)
//   11  captions, group labels, metadata lines
//   12  secondary body, buttons, inputs
//   13  body text, sidebar rows
//   15+ titles and headings
// Text under 10px is unreadable on a laptop screen, so this fails on any
// `text-[Npx]` class with N < 10 in src/ (.ts/.tsx) and any CSS
// `font-size` under 10px in src/styles. Pick 10 or 11 instead.

import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';

const root = new URL('../src/', import.meta.url).pathname;
const bad = [];

function walk(dir) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) {
      walk(p);
      continue;
    }
    const isCode = /\.(tsx?|jsx?)$/.test(name);
    const isCss = name.endsWith('.css');
    if (!isCode && !isCss) continue;
    readFileSync(p, 'utf8')
      .split('\n')
      .forEach((line, i) => {
        const re = isCode ? /text-\[(\d+(?:\.\d+)?)px\]/g : /font-size:\s*(\d+(?:\.\d+)?)px/g;
        for (const m of line.matchAll(re)) {
          if (parseFloat(m[1]) < 10) bad.push(`${relative(root, p)}:${i + 1}  ${m[0]}`);
        }
      });
  }
}

walk(root);
if (bad.length) {
  console.error(`Text below the 10px floor (use 10 for badges, 11 for captions):\n  ${bad.join('\n  ')}`);
  process.exit(1);
}
console.log('type scale ok');
