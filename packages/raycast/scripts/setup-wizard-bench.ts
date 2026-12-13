/**
 * M103 bench — the setup wizard engine hot path
 * (`docs/milestones/M103.md`, INV-16: budgets are code).
 *
 * Measures what a user pays per step run: the full seven-step wizard pass
 * against in-memory fakes (doctor parse + gateway validation, no
 * subprocess, no daemon) and the `parseDoctorReport` throughput on a
 * realistic 19-check M16 report. No browser, no network (M24 fakes).
 *
 * Run from the repository root:
 *
 *     pnpm --filter context-braid-raycast run bench:setup-wizard [repetitions]
 */
import { parseDoctorReport } from "../src/lib/doctorReport.ts";
import {
  WIZARD_STEP_IDS,
  emptyWizardState,
  runStep,
  type WizardDeps,
} from "../src/lib/setupWizard.ts";
import { reportFrom } from "../src/lib/setupWizard.test-helpers.ts";

const DEFAULT_REPS = 50;
const reps = Math.max(1, Number(process.argv[2] ?? DEFAULT_REPS) || DEFAULT_REPS);

function percentile(values: number[], fraction: number): number {
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(sorted.length - 1, Math.floor(sorted.length * fraction));
  return sorted[index] ?? 0;
}

/** A realistic 19-check doctor report (the M16 `run_all` set on a healthy Mac). */
const CHECK_IDS = [
  "daemon.alive", "run.permissions", "logs.permissions", "launch.agent", "binary.signature",
  "host.manifests", "tcc.accessibility", "tcc.screen_capture", "repos.root", "tools.git",
  "tools.gh", "disk.space", "clock.skew", "crash.loop", "forge.credentials",
  "update.selfcheck", "drop.transports", "drop.sessions", "drop.rotation",
];
const HEALTHY_REPORT = JSON.stringify(
  CHECK_IDS.map((id, index) => ({
    id,
    status: index === 2 ? "warn" : "pass",
    evidence: `evidence-for-${id} with a path like ~/Library/Logs/ContextBraid`,
    remedy_id: index === 2 ? "remedy.logs.permissions" : null,
  })),
);

const deps: WizardDeps = {
  doctor: async () => parseDoctorReport(HEALTHY_REPORT),
  doctorFix: async () => parseDoctorReport(HEALTHY_REPORT),
  gateway: {
    listRepos: async () => [
      { name: "context-braid", path: "/Dev/context-braid", pinned: true },
      { name: "guiwright", path: "/Dev/guiwright", pinned: false },
    ],
    addRepo: async (path) => ({ repo_name: "repo", path, pinned: true }),
    setRepoRoot: async () => undefined,
    getDashboard: async () => ({ browsers: ["chrome", "firefox"] }),
    getConfig: async () => ({ auto_download_zip: false, favorite_editor: "zed", notify_when_focused: false }),
    setConfig: async () => ["favorite_editor"],
  },
  notify: async () => undefined,
  nowMs: () => 1_700_000_000_000,
};

async function main(): Promise<void> {
  const parsed = parseDoctorReport(HEALTHY_REPORT);
  if (parsed.checks.length !== CHECK_IDS.length || !parsed.green) {
    throw new Error("bench fixture drifted: the 19-check report must parse healthy (one warn, zero fails)");
  }

  // Warm-up.
  for (let i = 0; i < 5; i++) {
    let state = emptyWizardState(0);
    for (const id of WIZARD_STEP_IDS) state = await runStep(id, deps, state);
    parseDoctorReport(HEALTHY_REPORT);
  }

  const fullPassMs: number[] = [];
  const parseMs: number[] = [];
  for (let i = 0; i < reps; i++) {
    const started = performance.now();
    let state = emptyWizardState(0);
    for (const id of WIZARD_STEP_IDS) state = await runStep(id, deps, state);
    if (Object.keys(state.outcomes).length !== WIZARD_STEP_IDS.length) {
      throw new Error("bench run did not complete every step");
    }
    fullPassMs.push(performance.now() - started);

    const parseStarted = performance.now();
    parseDoctorReport(HEALTHY_REPORT);
    parseMs.push(performance.now() - parseStarted);
  }

  function stats(values: number[]): { p50: number; p95: number; p99: number } {
    return { p50: percentile(values, 0.5), p95: percentile(values, 0.95), p99: percentile(values, 0.99) };
  }
  const pass = stats(fullPassMs);
  const parse = stats(parseMs);

  console.log(`M103 setup wizard bench — ${reps} repetitions`);
  console.log(
    `full 7-step pass (engine incl. doctor parse): p50 ${pass.p50.toFixed(2)} ms · p95 ${pass.p95.toFixed(2)} ms · p99 ${pass.p99.toFixed(2)} ms`,
  );
  console.log(
    `parseDoctorReport (${CHECK_IDS.length} checks): p50 ${parse.p50.toFixed(3)} ms · p95 ${parse.p95.toFixed(3)} ms · p99 ${parse.p99.toFixed(3)} ms`,
  );
}

void main();
