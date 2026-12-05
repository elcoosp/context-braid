/**
 * M33 T3 — adapter linter CLI (`pnpm adapter:lint`,
 * `docs/milestones/M33.md`): validates and lints every bundled
 * `*.adapter.json` (or a directory given as argv[2]) and exits non-zero when
 * any validation issue or error-severity lint finding is present.
 *
 * Usage:
 *   pnpm adapter:lint                      # lints packages/adapters/src/adapters
 *   node scripts/adapter-lint.mts <dir>    # lints an external adapter dir
 */
import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { lintAdapter, validateAdapter } from '../src/index.ts';
import type { AdapterManifest } from '../src/index.ts';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const targetDir = path.resolve(
  process.argv[2] ?? path.join(HERE, '../src/adapters'),
);

const files = readdirSync(targetDir).filter((file) => file.endsWith('.adapter.json')).sort();
if (files.length === 0) {
  console.error(`adapter-lint: no *.adapter.json files found in ${targetDir}`);
  process.exit(2);
}

let exitCode = 0;
for (const file of files) {
  const id = file.replace(/\.adapter\.json$/, '');
  let manifest: AdapterManifest;
  try {
    manifest = JSON.parse(readFileSync(path.join(targetDir, file), 'utf8')) as AdapterManifest;
  } catch (err) {
    console.error(`✗ ${id}: unreadable JSON: ${String(err)}`);
    exitCode = 1;
    continue;
  }
  const issues = validateAdapter(manifest);
  const findings = lintAdapter(manifest).filter((item) => item.severity === 'error');
  const warnings = lintAdapter(manifest).filter((item) => item.severity === 'warning');
  if (issues.length === 0 && findings.length === 0) {
    const note = warnings.length > 0 ? ` (${warnings.length} warning(s))` : '';
    console.log(`✓ ${id}: valid v1 adapter, lint clean${note}`);
    for (const warning of warnings) {
      console.log(`  ⚠ ${warning.rule} @ ${warning.path}: ${warning.message}`);
    }
  } else {
    exitCode = 1;
    console.error(`✗ ${id}:`);
    for (const item of issues) {
      console.error(`  ✗ validate ${item.code} @ ${item.path}: ${item.message}`);
    }
    for (const item of findings) {
      console.error(`  ✗ lint ${item.rule} @ ${item.path}: ${item.message}`);
    }
  }
}

if (exitCode !== 0) {
  console.error('adapter-lint: found errors (M33 A2 contract)');
}
process.exit(exitCode);
