/**
 * M127 — the Raycast side of the shortcut-map pins
 * (`docs/milestones/M127.md` T1/A2).
 *
 * The views render their action shortcuts from the generated
 * `SHORTCUT_MAP` (`design/shortcuts.json` via `scripts/shortcuts/sync.mjs`);
 * these tests pin the guarantees the map promises on this surface:
 *
 * - **A2** — no two actions in one Raycast context share a shortcut (the
 *   TS mirror of `scripts/shortcuts/check.mjs` and the Swift
 *   `ShortcutMapTests.conflictsAreEmpty`).
 * - **T1 alignment** — every `aligns` target resolves and carries the
 *   same key, so the app and Raycast tell one shortcut story (the ⌘E →
 *   ⌘O editor alignment and the ⌥A jump alignment ride these pins).
 * - **Uniformity** — every app window exposes the ⌘/ cheat-sheet entry
 *   the shared overlay renders.
 *
 * The drift guard (the views actually USE the map) is the compile-time
 * one: the views' `shortcut` props consume the accessor lookups, so a
 * renamed entry fails `tsc` here rather than drifting silently.
 */

import { describe, expect, it } from "vitest";

import { SHORTCUT_MAP, SHORTCUT_CONTEXT_IDS } from "./shortcutMap.gen";

/** The canonical comparison form for an entry: the accelerator text
 * (`Cmd+Shift+5`) or the Raycast modifiers+key — both normalized to
 * grammar-order modifiers + lowercase key (the same shape
 * `scripts/shortcuts/lib.mjs` produces). */
function canonical(entry: {
  accelerator?: string;
  raycast?: { modifiers: string[]; key: string };
}): string | null {
  if (entry.accelerator) {
    const parts = entry.accelerator.split("+");
    const key = (parts.pop() ?? "").toLowerCase();
    const order = ["ctrl", "alt", "shift", "cmd"];
    const modifiers = parts
      .map((m) =>
        m === "opt" || m === "option"
          ? "alt"
          : m === "control"
            ? "ctrl"
            : m.toLowerCase(),
      )
      .sort((a, b) => order.indexOf(a) - order.indexOf(b));
    return [...modifiers, key].join("+");
  }
  if (entry.raycast) {
    return canonicalModifiers(entry.raycast.modifiers, entry.raycast.key);
  }
  return null;
}

/** The canonical form of one Raycast modifiers+key pair. */
function canonicalModifiers(
  modifiers: string[] | undefined,
  key: string | undefined,
): string {
  const order = ["ctrl", "alt", "shift", "cmd"];
  const names = (modifiers ?? [])
    .map((m) =>
      m === "opt" || m === "option" ? "alt" : m === "control" ? "ctrl" : m,
    )
    .sort((a, b) => order.indexOf(a) - order.indexOf(b));
  return [...names, (key ?? "").toLowerCase()].join("+");
}

describe("the M127 shortcut map (raycast side)", () => {
  it("carries the map's contexts in generation order", () => {
    expect(SHORTCUT_CONTEXT_IDS).toEqual([
      "cockpit",
      "palette",
      "sessionDetail",
      "settings",
      "raycastCockpit",
      "raycastCockpitEmpty",
      "raycastAgentInbox",
      "raycastReviewQueue",
      "raycastMenuBar",
      "global",
    ]);
  });

  it("A2: no two actions in one context share a shortcut", () => {
    for (const context of SHORTCUT_CONTEXT_IDS) {
      const entries = SHORTCUT_MAP.filter((entry) => entry.context === context);
      const shortcuts = entries
        .map((entry) => canonical(entry))
        // Modifier-less entries (arrows, the scope prefixes, the bare
        // Raycast keys) and the config-owned global vocabulary never
        // collide — the rule judges bound combinations only.
        .filter((shortcut) => shortcut !== null);
      const seen = new Set<string>();
      for (const shortcut of shortcuts) {
        expect(seen.has(shortcut), `${context}: ${shortcut} bound twice`).toBe(
          false,
        );
        seen.add(shortcut);
      }
    }
  });

  it("A2: two actions in one context sharing a key would be caught", () => {
    // The rule's positive path, pinned on a synthetic mutation of the
    // shipped data (the same shape the conflict scan compares).
    const mutated = SHORTCUT_MAP.map((entry) =>
      entry.context === "raycastAgentInbox" && entry.id === "snooze"
        ? { ...entry, raycast: { modifiers: [], key: "e" as const } }
        : entry,
    );
    const inbox = mutated.filter(
      (entry) => entry.context === "raycastAgentInbox",
    );
    const shortcuts = inbox.map((entry) => canonical(entry));
    expect(new Set(shortcuts).size).toBeLessThan(shortcuts.length);
  });

  it("T1: every alignment target resolves and carries the same key", () => {
    const byId = new Map(
      SHORTCUT_MAP.map((entry) => [`${entry.context}.${entry.id}`, entry]),
    );
    for (const entry of SHORTCUT_MAP) {
      if (!entry.aligns) continue;
      const target = byId.get(entry.aligns);
      expect(target, `${entry.aligns} exists`).toBeDefined();
      expect(canonical(entry)).toBe(canonical(target!));
    }
  });

  it("T1: the editor action mirrors the app cockpit's ⌘O", () => {
    const raycast = SHORTCUT_MAP.find(
      (entry) =>
        entry.context === "raycastCockpit" && entry.id === "openInEditor",
    );
    const app = SHORTCUT_MAP.find(
      (entry) => entry.context === "cockpit" && entry.id === "openEditor",
    );
    expect(raycast?.raycast).toEqual({ modifiers: ["cmd"], key: "o" });
    expect(raycast?.aligns).toBe("cockpit.openEditor");
    expect(app?.glyph).toBe("⌘O");
  });

  it("T1: the jump action carries one key across both Raycast contexts", () => {
    const cockpit = SHORTCUT_MAP.find(
      (entry) => entry.context === "raycastCockpit" && entry.id === "jumpAlert",
    );
    const inbox = SHORTCUT_MAP.find(
      (entry) =>
        entry.context === "raycastAgentInbox" && entry.id === "jumpAlert",
    );
    expect(cockpit?.raycast).toEqual({ modifiers: ["opt"], key: "a" });
    expect(inbox?.raycast).toEqual({ modifiers: ["opt"], key: "a" });
    expect(inbox?.aligns).toBe("raycastCockpit.jumpAlert");
  });

  it("every app window exposes the ⌘/ cheat sheet", () => {
    for (const context of [
      "cockpit",
      "palette",
      "sessionDetail",
      "settings",
    ] as const) {
      const cheatSheet = SHORTCUT_MAP.find(
        (entry) => entry.context === context && entry.id === "cheatSheet",
      );
      expect(cheatSheet?.glyph).toBe("⌘/");
    }
  });

  it("the global vocabulary is config-owned, never fixed keys", () => {
    const globalEntries = SHORTCUT_MAP.filter(
      (entry) => entry.context === "global",
    );
    expect(globalEntries).toHaveLength(6);
    for (const entry of globalEntries) {
      expect(entry.raycast).toBeUndefined();
      expect(entry.note).toBeTruthy();
    }
  });
});
