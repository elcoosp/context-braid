import type { DoctorCheck, DoctorReport } from "./doctorReport";

/**
 * Test helper: builds a {@linkcode DoctorReport} from typed checks without
 * going through the JSON parser. Kept in a shared helper module so the
 * engine tests and the command tests construct identical fixtures (M24:
 * deterministic fakes over sleeps).
 */
export function reportFrom(checks: DoctorCheck[]): DoctorReport {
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
