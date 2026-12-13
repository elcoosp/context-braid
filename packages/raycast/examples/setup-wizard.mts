/**
 * M103 example — the Raycast setup wizard without Raycast (`docs/milestones/M103.md`).
 *
 * Runs the wizard engine end-to-end against the testkit's fake protocol-v2
 * daemon (a real UDS server) and a fake doctor, and demonstrates the three
 * plan behaviours: the seven plan steps reach green (A1), the state resumes
 * from the store (T2) and every step is individually re-runnable (A2 — the
 * engine step is re-run after a scripted failure, replacing its outcome).
 *
 * Run from the repository root:
 *
 *     pnpm --filter context-braid-raycast run example:setup-wizard
 * (or `node --experimental-strip-types packages/raycast/examples/setup-wizard.mts`)
 */
import { FakeBraidDaemon } from "@context-braid/testkit/fake-daemon";
import { reportFrom } from "../src/lib/setupWizard.test-helpers.ts";
import {
  WIZARD_STEP_IDS,
  emptyWizardState,
  loadWizardState,
  overallStatus,
  runStep,
  saveWizardState,
  skipStep,
  type KeyValueStore,
  type WizardDeps,
  type WizardStepId,
} from "../src/lib/setupWizard.ts";

function memoryStore(): KeyValueStore & { map: Map<string, string> } {
  const map = new Map<string, string>();
  return {
    map,
    async get(key) {
      return map.get(key) ?? null;
    },
    async set(key, value) {
      map.set(key, value);
    },
  };
}

function doctor(ok: boolean) {
  return async () =>
    reportFrom([
      { id: "daemon.alive", status: ok ? "pass" : "fail", evidence: ok ? "socket accepting connections" : "E1005", remedyId: ok ? null : "remedy.daemon.start" },
      { id: "update.selfcheck", status: ok ? "pass" : "warn", evidence: ok ? "feed reachable" : "feed unreachable", remedyId: "remedy.update.rollback" },
      { id: "host.manifests", status: "pass", evidence: "chrome + firefox manifests present", remedyId: null },
      { id: "run.permissions", status: "pass", evidence: "0700 run dir", remedyId: null },
      { id: "tcc.accessibility", status: "pass", evidence: "granted", remedyId: null },
      { id: "tcc.screen_capture", status: "skip", evidence: "not needed on this install", remedyId: null },
    ]);
}

async function main(): Promise<void> {
  const daemon = new FakeBraidDaemon();
  const socketPath = await daemon.start();
  daemon.setRepos([
    { name: "context-braid", path: "/Users/alice/Dev/context-braid", pinned: true },
    { name: "guiwright", path: "/Users/alice/Dev/guiwright", pinned: false },
  ]);
  daemon.setSnapshot([
    {
      repo_name: "context-braid",
      tabs: [{ browser: "chrome" }, { browser: "firefox" }],
    },
  ]);

  const store = memoryStore();
  let engineOk = false;
  let doctorCalls = 0;
  const deps: WizardDeps = {
    doctor: async () => {
      doctorCalls += 1;
      return doctor(engineOk || doctorCalls > 2)();
    },
    doctorFix: doctor(true),
    gateway: {
      listRepos: async () => {
        // One real protocol call through the fake daemon (the raycast-role
        // read scope the M9 matrix grants).
        const gateway = await import(`../src/lib/setupGateway.ts`);
        return gateway.createDaemonGateway({ socketPath }).listRepos();
      },
      addRepo: async (path) => ({ repo_name: path.split("/").pop() ?? "repo", path, pinned: true }),
      setRepoRoot: async () => undefined,
      getDashboard: async () => ({ browsers: ["chrome", "firefox"] }),
      getConfig: async () => ({ auto_download_zip: false, favorite_editor: "zed", notify_when_focused: false }),
      setConfig: async () => ["notify_when_focused"],
    },
    notify: async () => {
      console.log("  [notify] test alert shown");
    },
    nowMs: () => 1_700_000_000_000,
  };

  // The first run: the engine doctor reports the daemon down → step fails,
  // everything else proceeds (A1's honest non-green middle state).
  let state = emptyWizardState(deps.nowMs());
  for (const id of WIZARD_STEP_IDS) {
    state = await runStep(id, deps, state);
  }
  console.log(`first pass  → engine=${state.outcomes.engine?.status} overall=${overallStatus(state)}`);

  // T2: resume from the store after a "restart".
  await saveWizardState(store, state);
  const resumed = await loadWizardState(store);
  console.log(`resume      → recorded=${Object.keys(resumed?.outcomes ?? {}).length}/7 steps`);

  // A2: the engine step re-runs once the doctor is green; its outcome is
  // replaced in place.
  engineOk = true;
  state = await runStep("engine" as WizardStepId, deps, resumed ?? state);
  state = await runStep("finalHealth", deps, state);
  console.log(`re-run      → engine=${state.outcomes.engine?.status} overall=${overallStatus(state)}`);

  // T2: an explicit skip is honest, never green.
  state = skipStep("permissions", state, deps.nowMs() + 1);
  console.log(`skip        → permissions=${state.outcomes.permissions?.status} overall=${overallStatus(state)}`);

  await daemon.stop();
  console.log("M103 example done.");
}

void main();
