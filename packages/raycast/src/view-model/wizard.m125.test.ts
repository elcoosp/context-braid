import { describe, expect, it } from "vitest";
import { ProtocolErrorRejection } from "@context-braid/client";
import { codedStepDetail } from "./wizard";

/**
 * M125 T1/A2 (`docs/milestones/M125.md`) — "errors surface as raw
 * messages" is the exact complaint the row fixes: the setup wizard's step
 * failures and doctor evidence line carry the M102 coded failure (code id,
 * catalogue title, actionable remedy) instead of `String(err)`.
 */
describe("M125 T1 — view-model/wizard coded step failures", () => {
  it("renders a daemon error envelope as code + title + remedy", () => {
    const err = new ProtocolErrorRejection({
      code: 4000,
      message: "handler failed",
      title: "Handler failed",
      remedy: "Retry the request; if it persists, run `braid doctor`.",
    });
    expect(codedStepDetail(err)).toBe(
      "E4000 · Handler failed — Retry the request; if it persists, run `braid doctor`.",
    );
  });

  it("renders a transport failure as the E1005 fallback with the detail", () => {
    expect(codedStepDetail(new Error("socket down"))).toContain(
      "E1005 · Daemon socket unavailable",
    );
    expect(codedStepDetail(new Error("socket down"))).toContain("socket down");
  });
});
