import { describe, expect, it } from "vitest";
import {
  parseDoctorReport,
  summarizeDoctor,
  type DoctorCheck,
} from "./doctorReport";

/**
 * M103 (`docs/milestones/M103.md`) — the Raycast setup wizard's doctor
 * facade. Every test quotes the acceptance criterion it encodes:
 *
 * > **T1.** Steps: install/update engine (verified), choose repo roots,
 * > pair browsers (auto-pair preferred), enable platforms, grant
 * > permissions, send a test notification, show final health from
 * > `doctor`.
 *
 * The doctor is the wizard's evidence source: `braid doctor --json` emits
 * the M16 `CheckResult` array (`{id, status, evidence, remedy_id}`), and
 * the wizard reads per-check verdicts out of it.
 */

const RAW_REPORT = JSON.stringify([
  {
    id: "daemon.alive",
    status: "pass",
    evidence: "socket accepting connections",
    remedy_id: null,
  },
  {
    id: "update.selfcheck",
    status: "warn",
    evidence: "update feed unreachable, retrying",
    remedy_id: "remedy.update.rollback",
  },
  {
    id: "run.permissions",
    status: "pass",
    evidence: "0700 run dir",
    remedy_id: null,
  },
  {
    id: "tcc.accessibility",
    status: "fail",
    evidence: "not granted",
    remedy_id: "remedy.tcc.accessibility",
  },
]) satisfies string;

function check(id: string, partial: Partial<DoctorCheck> = {}): DoctorCheck {
  return {
    id,
    status: partial.status ?? "pass",
    evidence: partial.evidence ?? "ok",
    remedyId: partial.remedyId ?? null,
  };
}

describe("lib/doctorReport", () => {
  it("parses the M16 `--json` check array into typed checks", () => {
    const report = parseDoctorReport(RAW_REPORT);
    expect(report.check("daemon.alive")?.status).toBe("pass");
    expect(report.check("tcc.accessibility")).toEqual(
      check("tcc.accessibility", {
        status: "fail",
        evidence: "not granted",
        remedyId: "remedy.tcc.accessibility",
      }),
    );
    expect(report.checks).toHaveLength(4);
  });

  it("classifies green as zero failures (warns stay visible, INV-15)", () => {
    const report = parseDoctorReport(RAW_REPORT);
    expect(report.green).toBe(false);
    expect(report.failedIds).toEqual(["tcc.accessibility"]);
    expect(report.warnedIds).toEqual(["update.selfcheck"]);

    const green = parseDoctorReport(
      JSON.stringify([
        { id: "daemon.alive", status: "pass", evidence: "ok", remedy_id: null },
        {
          id: "update.selfcheck",
          status: "warn",
          evidence: "slow feed",
          remedy_id: "remedy.update.rollback",
        },
        {
          id: "clock.skew",
          status: "skip",
          evidence: "no NTP on this host",
          remedy_id: null,
        },
      ]),
    );
    expect(green.green).toBe(true);
    expect(green.failedIds).toHaveLength(0);
  });

  it("rejects malformed and oversized input instead of guessing (INV-15)", () => {
    expect(() => parseDoctorReport("")).toThrow(/empty/i);
    expect(() => parseDoctorReport("braid doctor: not json")).toThrow();
    expect(() => parseDoctorReport(JSON.stringify({ id: "x" }))).toThrow(
      /array/i,
    );
    expect(() =>
      parseDoctorReport(
        JSON.stringify([
          {
            id: "daemon.alive",
            status: "unknown",
            evidence: "",
            remedy_id: null,
          },
        ]),
      ),
    ).toThrow(/status/i);
    expect(() => parseDoctorReport(`"${"x".repeat(600_000)}"`)).toThrow(
      /large/i,
    );
  });

  it("summarizes counts for the wizard header", () => {
    const summary = summarizeDoctor(parseDoctorReport(RAW_REPORT));
    expect(summary).toEqual({
      total: 4,
      passed: 2,
      warned: 1,
      failed: 1,
      skipped: 0,
    });
  });
});
