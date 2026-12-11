// Inline docs are mandatory (root CLAUDE.md → "Documentation Is Mandatory").
// Fails when a Company-page TS file (components/org, the org view/stores/hooks,
// org-api, org types, drafts) lacks a header comment on line 1, or an export
// lacks a `/** */` doc right above it (a `// Section` label
// doesn't count). Run: `pnpm lint` or
// `node scripts/check-org-docs.mjs`. The Rust side is org/core/tests/docs.rs.

import { readFileSync, readdirSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const src = join(dirname(fileURLToPath(import.meta.url)), '..', 'src');
const files = [
  ...readdirSync(join(src, 'components/org')).filter((f) => /\.tsx?$/.test(f)).map((f) => `components/org/${f}`),
  'lib/org-api.ts',
  'lib/drafts.ts',
  'types/org.ts',
  'hooks/use-org-data.ts',
  'views/org-view.tsx',
  'stores/org-ui-store.ts',
];

const EXPORT = /^export (default )?(async )?(function|const|class|type|interface) (\w+)/;
const problems = [];
for (const file of files) {
  const lines = readFileSync(join(src, file), 'utf8').split('\n');
  if (!lines[0].startsWith('//') && !lines[0].startsWith('/*')) problems.push(`${file}: no header comment on line 1`);
  lines.forEach((line, i) => {
    const m = EXPORT.exec(line);
    if (!m) return;
    const above = (lines[i - 1] ?? '').trim();
    if (!above.endsWith('*/')) problems.push(`${file}:${i + 1}: export \`${m[4]}\` has no doc comment`);
  });
}

if (problems.length) {
  console.error(`Undocumented (${problems.length}):\n${problems.join('\n')}`);
  process.exit(1);
}
console.log(`docs ok: ${files.length} org files`);
