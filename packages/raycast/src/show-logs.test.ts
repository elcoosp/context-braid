import { beforeEach, describe, expect, it, vi } from "vitest";
import os from "node:os";
import path from "node:path";
import {
  __recorded,
  __resetRaycastMock,
} from "@context-braid/testkit/raycast-api";

vi.mock("./i18n", () => ({
  i18n: { _: ({ message }: { message: string }) => message },
}));

import Command from "./show-logs";

describe("show-logs command (M24 T2)", () => {
  beforeEach(() => {
    __resetRaycastMock();
  });

  it("opens the private 0700 logs directory and confirms via HUD (M15 T4)", async () => {
    await Command();
    const expected = path.join(os.homedir(), "Library", "Logs", "ContextBraid");
    expect(__recorded().opened).toEqual([expected]);
    expect(__recorded().huds).toEqual(["Opened ContextBraid logs"]);
    expect(__recorded().toasts).toEqual([]);
  });

  it("surfaces opener failures as a coded error toast, never a /tmp log (H-055, M125 T1)", async () => {
    __resetRaycastMock({ openShouldFail: true });
    await expect(Command()).rejects.toThrow("open failed in the mock");
    const toast = __recorded().toasts[0];
    expect(toast?.style).toBe("failure");
    expect(toast?.title).toBe("Could not open logs");
    expect(toast?.message).toContain("E1005 · Daemon socket unavailable");
    expect(toast?.message).toContain("open failed in the mock");
    expect(__recorded().huds).toEqual([]);
  });
});
