import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  __recorded,
  __resetRaycastMock,
} from "@context-braid/testkit/raycast-api";

// The @raycast/api surface resolves through the vitest alias to the shared
// testkit mock; the daemon transport and the i18n catalog are mocked here
// so the command logic is characterized without the Raycast runtime.
vi.mock("./socketClient", () => ({
  queryDaemon: vi.fn().mockResolvedValue({ ok: true }),
}));
vi.mock("./i18n", () => ({
  i18n: { _: ({ message }: { message: string }) => message },
}));

import Command from "./jump-alert";
import { queryDaemon } from "./socketClient";

describe("jump-alert command (M24 T2)", () => {
  beforeEach(() => {
    __resetRaycastMock();
    vi.mocked(queryDaemon).mockClear();
    vi.mocked(queryDaemon).mockResolvedValue({ ok: true });
  });

  it("sends jump_next_alert and shows the localized HUD", async () => {
    await Command();
    expect(queryDaemon).toHaveBeenCalledWith({ type: "jump_next_alert" });
    expect(__recorded().huds).toEqual(["Jumped to next agent alert"]);
    expect(__recorded().toasts).toEqual([]);
  });

  it("propagates daemon failures to the Raycast runtime", async () => {
    vi.mocked(queryDaemon).mockRejectedValueOnce(
      new Error("daemon unreachable"),
    );
    await expect(Command()).rejects.toThrow("daemon unreachable");
    expect(__recorded().huds).toEqual([]);
  });
});
