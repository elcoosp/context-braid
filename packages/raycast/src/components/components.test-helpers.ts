import { createElement } from "react";
import { vi } from "vitest";
import type { SessionActions } from "./ActionsPanel";

/**
 * The shared action-panel stub for the cockpit component suites (the
 * M101 T4 harness's `makeActions`, factored out so the per-milestone test
 * files share one definition).
 */
export function makeActions(): SessionActions {
  return {
    focusTab: vi.fn(),
    runDaemonAction: vi.fn(async (_label: string, run: () => Promise<void>) => {
      await run();
    }),
    cycleProject: vi.fn(async () => undefined),
    jumpNextAlert: vi.fn(async () => undefined),
    openInEditor: vi.fn(async () => undefined),
    openTerminal: vi.fn(async () => undefined),
    toggleMute: vi.fn(),
    copyDropPrompt: vi.fn(async () => undefined),
    toggleDetail: vi.fn(),
    pairFormTarget: createElement("div", { "data-testid": "pair-form-target" }),
    muteMinutes: 30,
    showDetail: true,
  };
}
