/**
 * The doctor facade for the Raycast setup wizard (M103 T1, `docs/milestones/M103.md`):
 * the wizard's evidence source is the existing M16 doctor (`braid doctor --json`,
 * the `CheckResult` array in `braid_daemon::doctor::mod`) — never a second
 * diagnosis implementation.
 *
 * The runner shells out to the installed `braid` CLI exactly like the M30
 * "verified commands" contract; the wizard never talks to the doctor over
 * IPC because the doctor inspects the machine (run dir, TCC, manifests),
 * not daemon state. Untrusted output is data (INV-11): parsing is bounded
 * and never interpolates evidence into commands.
 */
import { execFile } from "node:child_process";
import { i18n } from "../i18n";

/** Doctor check status (`CheckStatus`, serde lowercase). */
export type DoctorCheckStatus = "pass" | "warn" | "fail" | "skip";

/** One doctor `CheckResult` (M16 T2). */
export interface DoctorCheck {
  id: string;
  status: DoctorCheckStatus;
  evidence: string;
  remedyId: string | null;
}

/** A parsed doctor run: the checks plus derived verdicts. */
export interface DoctorReport {
  checks: DoctorCheck[];
  /** Green means zero failures; warns stay visible (INV-15). */
  green: boolean;
  failedIds: string[];
  warnedIds: string[];
  check(id: string): DoctorCheck | undefined;
}

const DOCTOR_STATUSES: readonly DoctorCheckStatus[] = [
  "pass",
  "warn",
  "fail",
  "skip",
];

/** Hard input bound: a doctor report is a few KB; anything larger is hostile (INV-10). */
export const DOCTOR_JSON_MAX_BYTES = 512 * 1024;

/** One coded parse failure — the caller surfaces the remedy, not the stack. */
export class DoctorReportError extends Error {}

function isCheckStatus(value: unknown): value is DoctorCheckStatus {
  return (
    typeof value === "string" &&
    (DOCTOR_STATUSES as readonly string[]).includes(value)
  );
}

/** Parses `braid doctor --json` stdout into a {@linkcode DoctorReport}. */
export function parseDoctorReport(raw: string): DoctorReport {
  if (raw.trim().length === 0) {
    throw new DoctorReportError(
      i18n._({ id: "doctorReportEmpty", message: "doctor output is empty" }),
    );
  }
  if (raw.length > DOCTOR_JSON_MAX_BYTES) {
    throw new DoctorReportError(
      i18n._({
        id: "doctorReportTooLarge",
        message: "doctor output is too large",
      }),
    );
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new DoctorReportError(
      i18n._({
        id: "doctorReportNotJson",
        message: "doctor output is not JSON",
      }),
    );
  }
  if (!Array.isArray(parsed)) {
    throw new DoctorReportError(
      i18n._({
        id: "doctorReportNotArray",
        message: "doctor output is not a check array",
      }),
    );
  }
  const checks: DoctorCheck[] = [];
  for (const entry of parsed) {
    if (typeof entry !== "object" || entry === null) {
      throw new DoctorReportError(
        i18n._({
          id: "doctorReportEntry",
          message: "doctor output has a malformed check entry",
        }),
      );
    }
    const record = entry as Record<string, unknown>;
    if (!isCheckStatus(record.status)) {
      throw new DoctorReportError(
        i18n._({
          id: "doctorReportStatus",
          message: "doctor check has an unknown status",
        }),
      );
    }
    const id = typeof record.id === "string" ? record.id : "";
    if (id.length === 0) {
      throw new DoctorReportError(
        i18n._({
          id: "doctorReportId",
          message: "doctor check is missing its id",
        }),
      );
    }
    checks.push({
      id,
      status: record.status,
      evidence: typeof record.evidence === "string" ? record.evidence : "",
      remedyId:
        typeof record.remedy_id === "string" && record.remedy_id.length > 0
          ? record.remedy_id
          : null,
    });
  }
  const failedIds = checks.filter((c) => c.status === "fail").map((c) => c.id);
  const warnedIds = checks.filter((c) => c.status === "warn").map((c) => c.id);
  const byId = new Map(checks.map((c) => [c.id, c] as const));
  return {
    checks,
    green: failedIds.length === 0,
    failedIds,
    warnedIds,
    check: (id: string) => byId.get(id),
  };
}

export interface DoctorSummary {
  total: number;
  passed: number;
  warned: number;
  failed: number;
  skipped: number;
}

/** Header-friendly counts for the wizard UI. */
export function summarizeDoctor(report: DoctorReport): DoctorSummary {
  let passed = 0;
  let warned = 0;
  let failed = 0;
  let skipped = 0;
  for (const check of report.checks) {
    switch (check.status) {
      case "pass":
        passed += 1;
        break;
      case "warn":
        warned += 1;
        break;
      case "fail":
        failed += 1;
        break;
      case "skip":
        skipped += 1;
        break;
    }
  }
  return { total: report.checks.length, passed, warned, failed, skipped };
}

export interface DoctorRunnerOptions {
  /** The CLI binary (default `braid`, overridable for tests). */
  command?: string;
  /** Per-invocation timeout in ms (default 15 000 — the doctor walks the disk). */
  timeoutMs?: number;
  /** Include the doctor's `--fix` pass (the wizard's "Fix problems", M103 T2). */
  fix?: boolean;
}

export type DoctorRunner = () => Promise<DoctorReport>;

function execDoctor(
  command: string,
  args: string[],
  timeoutMs: number,
): Promise<string> {
  return new Promise((resolve, reject) => {
    execFile(
      command,
      args,
      {
        timeout: timeoutMs,
        maxBuffer: DOCTOR_JSON_MAX_BYTES,
        windowsHide: true,
      },
      (err, stdout) => {
        if (err) {
          reject(err);
          return;
        }
        resolve(stdout);
      },
    );
  });
}

/**
 * The production runner: `braid doctor --json [--fix]`. Inject a stub in
 * tests (M24: fakes, not subprocesses) and in the `examples/` demo.
 */
export function createDoctorRunner(
  options: DoctorRunnerOptions = {},
): DoctorRunner {
  const command = options.command ?? "braid";
  const timeoutMs = options.timeoutMs ?? 15_000;
  const args = ["doctor", "--json"];
  if (options.fix) args.push("--fix");
  return async () =>
    parseDoctorReport(await execDoctor(command, args, timeoutMs));
}
