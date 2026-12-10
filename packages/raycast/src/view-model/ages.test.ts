import { describe, expect, it } from "vitest";
import { formatCommitAge, formatRelativeAge, shortenHomePath } from "./ages";

/**
 * Behavior-parity tests for the age formatting extracted from the cockpit
 * (M101 T1/T2: pure view-model functions in tested modules). The `now` clock
 * is injected so the functions stay deterministic (M24: fakes, not sleeps).
 */
describe("view-model/ages", () => {
  it("formats relative tab ages in minutes and hours", () => {
    const now = 1_700_000_040_000;
    expect(formatRelativeAge(now - 30_000, now)).toBe("just now");
    expect(formatRelativeAge(now - 90_000, now)).toBe("1m ago");
    expect(formatRelativeAge(now - 3_700_000, now)).toBe("1h ago");
    expect(formatRelativeAge(now - 90_000_000, now)).toBe("25h ago");
  });

  it("returns the empty string for missing timestamps and clamps future ones", () => {
    const now = 1_700_000_040_000;
    expect(formatRelativeAge(0, now)).toBe("");
    // The pre-M101 implementation clamps the diff at zero (Math.max), so a
    // future timestamp renders as "just now" — parity keeps that behavior.
    expect(formatRelativeAge(now + 5_000, now)).toBe("just now");
  });

  it("formats commit ages in minutes, hours and days", () => {
    const now = 1_700_000_040;
    expect(formatCommitAge(now - 30, now)).toBe("just now");
    expect(formatCommitAge(now - 120, now)).toBe("2m ago");
    expect(formatCommitAge(now - 7_200, now)).toBe("2h ago");
    expect(formatCommitAge(now - 172_800, now)).toBe("2d ago");
    expect(formatCommitAge(0, now)).toBe("");
  });

  it("shortens absolute home paths to ~/ notation", () => {
    expect(shortenHomePath("/Users/alice/Dev/repo")).toBe("~/Dev/repo");
    expect(shortenHomePath("/tmp/other")).toBe("/tmp/other");
  });
});
