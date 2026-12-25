/**
 * M127 example — print the keyboard shortcut map end to end.
 *
 * The runnable consumer of the generated map the milestone's protocol
 * asks for: it renders every context's table (the same rows the ⌘/ cheat
 * sheets and the Raycast panels consume), runs the A2 conflict scan and
 * the T1 alignment check, and exits non-zero when either gate fails.
 *
 * Run: `pnpm --filter context-braid-raycast example:shortcut-map`
 * (regenerate first with `pnpm run shortcuts:sync` if the map moved).
 */

import {
  SHORTCUT_CONTEXT_IDS,
  SHORTCUT_MAP,
} from "../src/shortcutMap.gen";

/** The canonical comparison form (the pipeline's shape). */
function canonical(entry: {
  accelerator?: string;
  raycast?: { modifiers: string[]; key: string };
}): string | null {
  if (entry.accelerator) {
    const parts = entry.accelerator.split("+");
    const key = (parts.pop() ?? "").toLowerCase();
    const order = ["ctrl", "alt", "shift", "cmd"];
    const modifiers = parts
      .map((m) => (m === "opt" || m === "option" ? "alt" : m === "control" ? "ctrl" : m.toLowerCase()))
      .sort((a, b) => order.indexOf(a) - order.indexOf(b));
    return [...modifiers, key].join("+");
  }
  if (entry.raycast) {
    const order = ["ctrl", "alt", "shift", "cmd"];
    const modifiers = (entry.raycast.modifiers ?? [])
      .map((m) => (m === "opt" ? "alt" : m))
      .sort((a, b) => order.indexOf(a) - order.indexOf(b));
    return [...modifiers, entry.raycast.key.toLowerCase()].join("+");
  }
  return null;
}

let failures = 0;
for (const context of SHORTCUT_CONTEXT_IDS) {
  const entries = SHORTCUT_MAP.filter((entry) => entry.context === context);
  console.log(`\n== ${context} (${entries.length} actions) ==`);
  for (const entry of entries) {
    const aligns = entry.aligns ? ` (aligns ${entry.aligns})` : "";
    console.log(`  ${entry.glyph.padEnd(6)} ${entry.title}${aligns}`);
    if (entry.note) console.log(`         · ${entry.note}`);
  }
  // A2: no two bound actions in one context share a shortcut.
  const bound = entries
    .map((entry) => ({ id: entry.id, shortcut: canonical(entry) }))
    .filter((entry): entry is { id: string; shortcut: string } => entry.shortcut !== null);
  const seen = new Map<string, string>();
  for (const { id, shortcut } of bound) {
    const other = seen.get(shortcut);
    if (other) {
      console.error(`  A2 VIOLATION: ${other} and ${id} both bind ${shortcut}`);
      failures += 1;
    }
    seen.set(shortcut, id);
  }
}

// T1: every alignment target resolves and agrees.
const byId = new Map(SHORTCUT_MAP.map((entry) => [`${entry.context}.${entry.id}`, entry]));
for (const entry of SHORTCUT_MAP) {
  if (!entry.aligns) continue;
  const target = byId.get(entry.aligns);
  if (!target) {
    console.error(`T1 VIOLATION: ${entry.aligns} does not exist`);
    failures += 1;
    continue;
  }
  if (canonical(entry) !== canonical(target)) {
    console.error(
      `T1 VIOLATION: ${entry.context}.${entry.id} disagrees with ${entry.aligns}`,
    );
    failures += 1;
  }
}

console.log(
  `\n${SHORTCUT_MAP.length} entries across ${SHORTCUT_CONTEXT_IDS.length} contexts — ` +
    `${failures === 0 ? "0 conflicts, 0 alignment violations" : `${failures} violation(s)`}`,
);
process.exit(failures === 0 ? 0 : 1);
