/// <reference lib="dom" />
// @vitest-environment jsdom
// M129 slice 4 — U-011 (docs/usability/findings.toml): the setup wizard's
// `persist` swallowed `saveWizardState` failures — the step toast reported
// success while the store refused the document, so the wizard presented
// progress that the next launch would not have (the INV-15 violation
// class). The fix is the honest persistence decision, pressed here through
// the real rendered command: a refused save reverts the presentation to the
// last stored state and names the failure on a toast; an accepted save
// keeps the happy path untouched.
import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  LocalStorage,
  __recorded,
  __recordedActions,
  __recordedEffects,
  __resetRaycastMock,
} from "@context-braid/testkit/raycast-api";

vi.mock("./i18n", () => ({
  i18n: { _: ({ message }: { message: string }) => message },
  initI18n: () => undefined,
}));

vi.mock("./lib/doctorReport", () => ({
  createDoctorRunner: vi.fn(() => async () => ({ checks: [] })),
}));
vi.mock("./lib/setupGateway", () => ({
  createDaemonGateway: vi.fn(() => ({})),
}));

import SetupWizardCommand from "./setup-wizard";
import { WIZARD_STATE_KEY, type WizardState } from "./lib/setupWizard";

function items(container: HTMLElement): Element[] {
  return Array.from(
    container.querySelectorAll('[data-testid="raycast-list-item"]'),
  );
}

function pressAction(title: string): (() => void) | undefined {
  return __recordedActions().find((a) => a.title === title)?.onAction;
}

/** A stored document with one skipped step, as a previous session left it. */
function storedState(): WizardState {
  return {
    version: 1,
    startedAtMs: 1_000,
    updatedAtMs: 2_000,
    outcomes: {
      engine: { status: "skip", detail: "current", data: {}, atMs: 2_000 },
    },
  };
}

beforeEach(() => {
  LocalStorage.removeItem(WIZARD_STATE_KEY);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("M129 slice 4 — U-011 a refused save reverts and names itself", () => {
  beforeEach(() => {
    __resetRaycastMock({ storageShouldFail: true });
  });

  it("a refused skip reverts the presented state and shows the failure toast", async () => {
    const { container } = render(<SetupWizardCommand />);
    await vi.waitFor(() => {
      if (items(container).length === 0) throw new Error("no rows yet");
    });
    const press = pressAction("Skip Step");
    expect(press).toBeDefined();
    await press?.();
    await vi.waitFor(() => {
      const failure = __recorded().toasts.find((t) => t.style === "failure");
      expect(failure?.title).toBe("Progress not saved");
      expect(failure?.message).toContain("Re-run the step");
    });
    // The write was attempted once against the real store seam and refused.
    expect(__recordedEffects().storageWrites.map((w) => w.key)).toEqual([
      WIZARD_STATE_KEY,
    ]);
    expect(LocalStorage.getItem(WIZARD_STATE_KEY)).toBeUndefined();
    // The presentation reverted: no step renders as done, so the run action
    // stays in its pending form and never the re-run form.
    const titles = __recordedActions().map((a) => a.title);
    expect(titles).not.toContain("Re-run Step");
    expect(
      __recorded().toasts.some((t) => t.style === "success"),
    ).toBe(false);
  });

  it("a refused reset keeps the stored state and skips the success toast", async () => {
    // Seed with writes enabled, then re-arm the refusal for the run.
    __resetRaycastMock();
    LocalStorage.setItem(WIZARD_STATE_KEY, JSON.stringify(storedState()));
    __resetRaycastMock({ storageShouldFail: true });
    const { container } = render(<SetupWizardCommand />);
    await vi.waitFor(() => {
      if (items(container).length === 0) throw new Error("no rows yet");
    });
    const press = pressAction("Reset Wizard");
    expect(press).toBeDefined();
    await press?.();
    await vi.waitFor(() => {
      const failure = __recorded().toasts.find((t) => t.style === "failure");
      expect(failure?.title).toBe("Progress not saved");
    });
    // The stored document is untouched and the reset is not announced.
    expect(LocalStorage.getItem(WIZARD_STATE_KEY)).toContain('"engine"');
    expect(
      __recorded().toasts.some(
        (t) => t.style === "success" && t.title === "Wizard reset",
      ),
    ).toBe(false);
  });
});

describe("M129 slice 4 — U-011 the accepted path stays the happy path", () => {
  beforeEach(() => {
    __resetRaycastMock();
  });

  it("an accepted skip persists the document and offers the re-run", async () => {
    const { container } = render(<SetupWizardCommand />);
    await vi.waitFor(() => {
      if (items(container).length === 0) throw new Error("no rows yet");
    });
    const press = pressAction("Skip Step");
    await press?.();
    await vi.waitFor(() => {
      expect(LocalStorage.getItem(WIZARD_STATE_KEY)).toBeDefined();
    });
    expect(__recordedEffects().storageWrites.map((w) => w.key)).toEqual([
      WIZARD_STATE_KEY,
    ]);
    expect(
      __recorded().toasts.some((t) => t.style === "failure"),
    ).toBe(false);
    const stored = JSON.parse(
      LocalStorage.getItem(WIZARD_STATE_KEY) ?? "{}",
    ) as WizardState;
    expect(stored.outcomes.engine?.status).toBe("skip");
    // The skip action is fire-and-forget: wait for the re-render that
    // follows the accepted write to offer the re-run form.
    await vi.waitFor(() => {
      expect(__recordedActions().map((a) => a.title)).toContain("Re-run Step");
    });
  });
});
