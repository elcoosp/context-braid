import { describe, expect, it } from "vitest";
import * as fs from "node:fs";
import * as path from "node:path";

/**
 * M101 (`docs/milestones/M101.md`) acceptance criterion A1, pinned verbatim:
 *
 *   "No Raycast source file exceeds 300 lines; coverage ≥ 70 % for
 *    view-model code."
 *
 * The line budget is the milestone's anti-regression gate for the cockpit
 * componentization: the pre-M101 `index.tsx` was 1,263 lines (M101 §Why
 * this matters), and the budget keeps future view logic from re-growing a
 * monolith. Generated code (`*.gen.ts`, emitted by `cargo run -p xtask --
 * registry` and drift-checked in CI by the same command) is not hand-written
 * source and is excluded, matching the criterion's intent.
 */
const MAX_LINES = 300;
const SRC_ROOT = path.resolve(__dirname, ".");

function listSourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...listSourceFiles(full));
    } else if (
      /\.(ts|tsx)$/.test(entry.name) &&
      !entry.name.endsWith(".gen.ts")
    ) {
      out.push(full);
    }
  }
  return out;
}

describe("M101 A1 — no Raycast source file exceeds 300 lines", () => {
  it("keeps every hand-written source file within the milestone budget", () => {
    const offenders = listSourceFiles(SRC_ROOT)
      .map((file) => ({
        file: path.relative(SRC_ROOT, file),
        lines: fs.readFileSync(file, "utf8").split("\n").length,
      }))
      .filter((entry) => entry.lines > MAX_LINES);
    expect(
      offenders
        .map((entry) => `${entry.file}: ${entry.lines} lines`)
        .join("\n"),
    ).toBe("");
  });

  it("excludes generated registry code from the budget (M101 A1 scope note)", () => {
    const generated = path.join(SRC_ROOT, "registry.gen.ts");
    expect(fs.existsSync(generated)).toBe(true);
    expect(
      fs.readFileSync(generated, "utf8").split("\n").length,
    ).toBeGreaterThan(MAX_LINES);
  });
});
