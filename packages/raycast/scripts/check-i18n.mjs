#!/usr/bin/env node
/**
 * H-069 (M0): locale completeness check that works with the aligned lingui
 * v5 toolchain (the old script called `lingui check missing`, a v6-only
 * command). Fails when any non-header message is untranslated, mirroring
 * AGENTS.md's "0 missing translations across all 7 locales".
 */
import fs from 'node:fs';
import path from 'node:path';

const localesDir = path.join(process.cwd(), 'src', 'locales');
const locales = fs.readdirSync(localesDir).filter((d) => !d.startsWith('.'));
const problems = [];
for (const locale of locales) {
  const po = fs.readFileSync(path.join(localesDir, locale, 'messages.po'), 'utf8');
  const entries = po.split('\n\n');
  for (const entry of entries) {
    const ids = [...entry.matchAll(/msgid "((?:[^"\\]|\\.)*)"/g)];
    const strs = [...entry.matchAll(/msgstr "((?:[^"\\]|\\.)*)"/g)];
    if (!ids.length || !strs.length) continue;
    const msgid = ids[0][1];
    const msgstr = strs.map((s) => s[1]).join('');
    if (msgid.length > 0 && msgstr.trim().length === 0) {
      problems.push(`${locale}: missing translation for "${msgid}"`);
    }
  }
}
if (problems.length > 0) {
  console.error(`i18n:check failed — ${problems.length} missing translations:`);
  for (const p of problems) console.error(`  ${p}`);
  process.exit(1);
}
console.log(`i18n:check ok — ${locales.length} locales fully translated`);
