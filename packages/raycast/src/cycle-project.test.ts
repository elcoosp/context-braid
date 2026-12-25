import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  __recorded,
  __resetRaycastMock,
} from "@context-braid/testkit/raycast-api";

vi.mock("./i18n", () => ({
  i18n: { _: ({ message }: { message: string }) => message },
}));
vi.mock("./socketClient", () => ({
  queryDaemon: vi.fn().mockResolvedValue({ ok: true }),
}));

import Command from "./cycle-project";
import { queryDaemon } from "./socketClient";

describe("cycle-project command (M24 T2)", () => {
  beforeEach(() => {
    __resetRaycastMock();
    vi.mocked(queryDaemon).mockClear();
    vi.mocked(queryDaemon).mockResolvedValue({ ok: true });
  });

  it("forwards cycle_project with no repo restriction", async () => {
    await Command();
    expect(queryDaemon).toHaveBeenCalledWith({
      type: "cycle_project",
      repo_name: null,
    });
    expect(__recorded().toasts).toEqual([]);
  });

  it("surfaces failures as a coded error toast and rethrows (H-055, M125 T1)", async () => {
    vi.mocked(queryDaemon).mockRejectedValueOnce(new Error("socket down"));
    await expect(Command()).rejects.toThrow("socket down");
    expect(__recorded().toasts).toEqual([
      {
        style: "failure",
        title: "Cycle failed",
        message: expect.stringContaining("E1005 · Daemon socket unavailable"),
      },
    ]);
  });
});
