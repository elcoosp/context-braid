import { describe, expect, it } from "vitest";
import { ProtocolErrorRejection } from "@context-braid/client";
import { toCodedFailure } from "./actionErrors";

/**
 * M102 A2 (`docs/milestones/M102.md`) — "Every action failure shows a
 * coded, localized, actionable toast." Daemon error envelopes carry the
 * M29 catalogue's localized title/remedy; transport failures map onto the
 * E1005 entry of the generated client catalogue.
 */
describe("M102 A2 — coded action failures", () => {
  it("maps a daemon error envelope onto code + localized title + remedy", () => {
    const err = new ProtocolErrorRejection({
      code: 4000,
      message: "handler failed",
      title: "Handler failed",
      remedy:
        "Retry the request; if it persists, run `braid doctor` and attach the report.",
    });
    const failure = toCodedFailure(err);
    expect(failure.code).toBe(4000);
    expect(failure.codeId).toBe("E4000");
    expect(failure.title).toBe("Handler failed");
    expect(failure.remedy).toContain("braid doctor");
  });

  it("falls back to the generated catalogue when the envelope omits copy", () => {
    const err = new ProtocolErrorRejection({
      code: 3002,
      message: "unknown method",
    });
    const failure = toCodedFailure(err);
    expect(failure.codeId).toBe("E3002");
    expect(failure.title).toBe("Unknown method or empty required field");
    expect(failure.remedy).toContain("protocol v2 catalogue");
  });

  it("maps transport failures onto the E1005 daemon-unavailable entry", () => {
    const failure = toCodedFailure(new Error("connect ENOENT /run/braid.sock"));
    expect(failure.codeId).toBe("E1005");
    expect(failure.code).toBe(1005);
    expect(failure.remedy).toContain("braid daemon");
  });
});
