/// <reference lib="dom" />
// @vitest-environment jsdom
// M129 slice 3 — round-3 honest-feedback decisions: the shared copy and
// preference-sync helpers (lib/feedback), the cockpit action wrapper's
// coded failure body (U-017) and the jump-alert no-view command's coded
// failure toast (U-014). Each test pins one ledger finding
// (docs/usability/findings.toml) through the real seam the user drives.
// A2: "Top issues are tracked and closed or scheduled."
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  __recorded,
  __recordedEffects,
  __resetRaycastMock,
} from "@context-braid/testkit/raycast-api";

vi.mock("./i18n", () => ({
  i18n: { _: ({ message }: { message: string }) => message },
  initI18n: () => undefined,
}));

const { queryDaemon } = vi.hoisted(() => ({ queryDaemon: vi.fn() }));
vi.mock("./socketClient", () => ({
  queryDaemon,
  ProjectWorkspace: {},
  TabContext: {},
}));

import Command from "./jump-alert";
import {
  copyTitles,
  copyWithFeedback,
  syncDaemonPreferences,
} from "./lib/feedback";
import { runDaemonAction } from "./lib/daemonActions";

const FULL_PREFS = {
  auto_download_zip: false,
  favorite_editor: "zed",
  notify_when_focused: false,
};

beforeEach(() => {
  __resetRaycastMock();
  queryDaemon.mockReset();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("M129 round 3 — lib/feedback honest decisions", () => {
  it("copyWithFeedback records the content and confirms on success", async () => {
    const outcome = await copyWithFeedback("braid doctor", copyTitles());
    expect(outcome.copied).toBe(true);
    expect(__recordedEffects().clipboardCopies).toEqual([
      { content: "braid doctor", options: undefined },
    ]);
    expect(__recorded().toasts[0]?.style).toBe("success");
  });

  it("names a rejected clipboard write on the failure toast (U-015: never silent)", async () => {
    __resetRaycastMock({ clipboardShouldFail: true });
    const outcome = await copyWithFeedback("braid doctor", copyTitles());
    expect(outcome.copied).toBe(false);
    const toast = __recorded().toasts[0];
    expect(toast?.style).toBe("failure");
    expect(toast?.title).toBe("Copy failed");
    expect(toast?.message).toContain("E1005 ·");
    expect(__recordedEffects().clipboardCopies).toEqual([]);
  });

  it("syncDaemonPreferences reports the daemon's config.set rejection (U-016)", async () => {
    const controller = {
      requestAction: vi.fn(async () => {
        throw new Error("scope denied");
      }),
    };
    const applied = await syncDaemonPreferences(
      controller as never,
      FULL_PREFS,
    );
    expect(applied).toBe(false);
    const toast = __recorded().toasts[0];
    expect(toast?.style).toBe("failure");
    expect(toast?.title).toContain("E1005 ·");
  });

  it("syncDaemonPreferences applies silently on success", async () => {
    const controller = { requestAction: vi.fn(async () => ({})) };
    const applied = await syncDaemonPreferences(
      controller as never,
      FULL_PREFS,
    );
    expect(applied).toBe(true);
    expect(controller.requestAction).toHaveBeenCalledWith(
      "config.set",
      FULL_PREFS,
    );
    expect(__recorded().toasts).toEqual([]);
  });
});

describe("M129 round 3 — U-017 runDaemonAction carries the coded catalogue", () => {
  it("the failure toast body is the coded failure, never raw String(err)", async () => {
    await runDaemonAction("my-repo", async () => {
      throw new Error("boom");
    });
    const toast = __recorded().toasts[0];
    expect(toast?.style).toBe("failure");
    expect(toast?.title).toBe("Action failed");
    expect(toast?.message).toContain("E1005 ·");
    expect(toast?.message).not.toBe("boom");
  });
});

describe("M129 round 3 — U-014 the jump-alert command fails honestly", () => {
  it("surfaces a daemon failure as the coded failure toast (H-055 pattern)", async () => {
    queryDaemon.mockRejectedValue(new Error("socket down"));
    await expect(Command()).rejects.toThrow("socket down");
    const toast = __recorded().toasts[0];
    expect(toast?.style).toBe("failure");
    expect(toast?.message).toContain("E1005 ·");
    expect(__recorded().huds).toEqual([]);
  });

  it("confirms the jump via HUD on success", async () => {
    queryDaemon.mockResolvedValue({ ok: true });
    await Command();
    expect(queryDaemon).toHaveBeenCalledWith({ type: "jump_next_alert" });
    expect(__recorded().huds).toEqual(["Jumped to next agent alert"]);
    expect(__recorded().toasts).toEqual([]);
  });
});
