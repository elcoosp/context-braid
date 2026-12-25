import { describe, expect, it } from "vitest";
import { ProtocolErrorRejection } from "@context-braid/client";
import { menuBarActionFailure, zeroReposNote } from "./menuBar";

/**
 * M125 T1/A2 (`docs/milestones/M125.md`) — the menu bar's honest states:
 * the live-but-zero-repos popover explains itself instead of rendering no
 * items (A2), and every menu-bar action failure surfaces as a coded,
 * actionable HUD line (the M102 A2 contract, previously swallowed with
 * `.catch(() => undefined)`).
 */
describe("M125 T1 — view-model/menuBar honest states", () => {
  it("gives the zero-repos popover an explained entry with a remedy", () => {
    const note = zeroReposNote();
    expect(note.title.length).toBeGreaterThan(0);
    expect(note.tooltip).toContain("braid repos add");
  });

  it("maps a daemon error envelope onto a coded HUD line", () => {
    const err = new ProtocolErrorRejection({
      code: 2003,
      message: "role refused",
      title: "Method not allowed for role",
      remedy: "Reconnect with a role that holds the required capability.",
    });
    const failure = menuBarActionFailure(err);
    expect(failure.title).toBe("E2003 · Method not allowed for role");
    expect(failure.message).toContain("required capability");
  });

  it("maps a transport failure onto the E1005 HUD line", () => {
    const failure = menuBarActionFailure(new Error("socket down"));
    expect(failure.title).toBe("E1005 · Daemon socket unavailable");
    expect(failure.message).toContain("socket down");
  });
});
