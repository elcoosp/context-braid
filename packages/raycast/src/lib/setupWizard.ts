/**
 * The setup wizard engine (M103, `docs/milestones/M103.md`): a resumable,
 * individually re-runnable seven-step flow that drives a new user to a
 * green doctor state (A1) using only existing seams — the M16 doctor CLI
 * for machine evidence and the protocol v2 catalogue for daemon state.
 *
 * > **T1.** Steps: install/update engine (verified), choose repo roots,
 * > pair browsers (auto-pair preferred), enable platforms, grant
 * > permissions, send a test notification, show final health from
 * > `doctor`.
 * > **T2.** Resume-able state, skip options, and a "Fix problems" entry
 * > that runs `doctor --fix`.
 * > **A2.** Every step is individually re-runnable.
 *
 * The engine is pure TypeScript (M0 H-068): the doctor, the daemon
 * gateway, the notifier and the clock are injected, so tests and the
 * `examples/` demo run deterministically without a Raycast host (M24).
 * Per-step evidence gathering lives in `setupSteps.ts` (M101 A1 budget);
 * this module owns the state model and the run/skip/resume semantics.
 * Outcomes carry non-sensitive evidence only (INV-11); labels live in the
 * localized command layer (INV-07).
 */
import { i18n } from "../i18n";
import type { DoctorReport } from "./doctorReport";
import { STEP_RUNNERS } from "./setupSteps";

/** The plan-pinned step order (M103 T1). */
export const WIZARD_STEP_IDS = [
  "engine",
  "repoRoots",
  "pairBrowsers",
  "enablePlatforms",
  "permissions",
  "testNotification",
  "finalHealth",
] as const;

export type WizardStepId = (typeof WIZARD_STEP_IDS)[number];

export type StepStatus = "pass" | "fail" | "skip";

/** One recorded step run. `detail` is evidence text, never a secret. */
export interface StepOutcome {
  status: StepStatus;
  detail: string;
  data: Record<string, unknown>;
  atMs: number;
}

export interface WizardState {
  version: 1;
  startedAtMs: number;
  updatedAtMs: number;
  outcomes: { [K in WizardStepId]?: StepOutcome };
}

/** The minimal persistence seam; the command wires `LocalStorage` in. */
export interface KeyValueStore {
  get(key: string): Promise<string | null>;
  set(key: string, value: string): Promise<void>;
  remove?(key: string): Promise<void>;
}

export const WIZARD_STATE_KEY = "setupWizard.state.v1";

/** Bounded state document (INV-13): a handful of outcomes, nothing else. */
const WIZARD_STATE_MAX_BYTES = 32 * 1024;

/** One repository catalogue entry (`repo.list`, M66 T3). */
export interface WizardRepoEntry {
  name: string;
  path: string;
  pinned: boolean;
}

export interface RepoAddResult {
  repo_name: string;
  path: string;
  pinned: boolean;
}

export interface WizardConfig {
  auto_download_zip: boolean;
  favorite_editor: string;
  notify_when_focused: boolean;
}

/**
 * The daemon reads/writes the wizard needs (M9 scope matrix: the raycast
 * role holds Read + Act + Configure for every method used here).
 */
export interface WizardGateway {
  listRepos(): Promise<WizardRepoEntry[]>;
  addRepo(path: string): Promise<RepoAddResult>;
  setRepoRoot(rootDir: string): Promise<void>;
  getDashboard(): Promise<{ browsers: string[] }>;
  getConfig(): Promise<WizardConfig>;
  setConfig(patch: {
    auto_download_zip?: boolean;
    notify_when_focused?: boolean;
    favorite_editor?: string;
  }): Promise<string[]>;
}

/** The injected world: doctor runs, daemon calls, notification, clock. */
export interface WizardDeps {
  doctor: () => Promise<DoctorReport>;
  /** "Fix problems" (M103 T2): the doctor's own `--fix` pass. */
  doctorFix: () => Promise<DoctorReport>;
  gateway: WizardGateway;
  notify: () => Promise<void>;
  nowMs: () => number;
}

export function emptyWizardState(startedAtMs: number): WizardState {
  return { version: 1, startedAtMs, updatedAtMs: startedAtMs, outcomes: {} };
}

/** Serializes the state for the store (T2 resume). */
export function serializeWizardState(state: WizardState): string {
  return JSON.stringify(state);
}

/** Parses a stored state; `null` when absent, corrupt, foreign or oversized. */
export function parseWizardState(raw: string): WizardState | null {
  if (raw.length > WIZARD_STATE_MAX_BYTES) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null) return null;
  const candidate = parsed as Partial<WizardState> & { version?: number };
  if (candidate.version !== 1) return null;
  if (
    typeof candidate.startedAtMs !== "number" ||
    typeof candidate.updatedAtMs !== "number"
  ) {
    return null;
  }
  if (typeof candidate.outcomes !== "object" || candidate.outcomes === null)
    return null;
  const outcomes: WizardState["outcomes"] = {};
  for (const id of WIZARD_STEP_IDS) {
    const rawOutcome = (candidate.outcomes as Record<string, unknown>)[id];
    if (typeof rawOutcome !== "object" || rawOutcome === null) continue;
    const record = rawOutcome as Partial<StepOutcome>;
    if (
      (record.status === "pass" ||
        record.status === "fail" ||
        record.status === "skip") &&
      typeof record.detail === "string" &&
      typeof record.atMs === "number" &&
      typeof record.data === "object" &&
      record.data !== null
    ) {
      outcomes[id] = {
        status: record.status,
        detail: record.detail.slice(0, 2_000),
        data: record.data as Record<string, unknown>,
        atMs: record.atMs,
      };
    }
  }
  return {
    version: 1,
    startedAtMs: candidate.startedAtMs,
    updatedAtMs: candidate.updatedAtMs,
    outcomes,
  };
}

export async function saveWizardState(
  store: KeyValueStore,
  state: WizardState,
): Promise<void> {
  await store.set(WIZARD_STATE_KEY, serializeWizardState(state));
}

/** The honest persistence outcome (M129 U-011, `docs/usability/findings.toml`):
 * the wizard never presents progress the store refused to keep. A refused
 * save reverts the presentation to the last state actually stored, so the
 * session view matches what the next launch will show (INV-15), and the
 * command names the failure on its toast — the same revert-and-notice shape
 * the extension fix pass gave its toggles (U-002/U-010). */
export interface WizardPersistOutcome {
  /** The state to present: `next` when stored, otherwise `previous`. */
  state: WizardState;
  /** Whether the store accepted the document. */
  persisted: boolean;
}

/** Decides the post-save presentation: an accepted save keeps the new
 * state, a refusal reverts to `previous`. Pure, so tests pin it
 * deterministically (M24). */
export function wizardPersistOutcome(
  previous: WizardState,
  next: WizardState,
  persisted: boolean,
): WizardPersistOutcome {
  return persisted
    ? { state: next, persisted: true }
    : { state: previous, persisted: false };
}

/** Attempts the save and reports whether the store accepted it — never
 * throws, because the decision (not the raw error) owns the presentation. */
export async function trySaveWizardState(
  store: KeyValueStore,
  state: WizardState,
): Promise<boolean> {
  try {
    await saveWizardState(store, state);
    return true;
  } catch {
    return false;
  }
}

export async function loadWizardState(
  store: KeyValueStore,
): Promise<WizardState | null> {
  const raw = await store.get(WIZARD_STATE_KEY);
  if (raw === null || raw === undefined) return null;
  return parseWizardState(raw);
}

/** Steps still lacking an outcome, in plan order. */
export function pendingSteps(state: WizardState): WizardStepId[] {
  return WIZARD_STEP_IDS.filter((id) => state.outcomes[id] === undefined);
}

/** Steps recorded as failed — the "Fix problems" targets. */
export function failedSteps(state: WizardState): WizardStepId[] {
  return WIZARD_STEP_IDS.filter((id) => state.outcomes[id]?.status === "fail");
}

export type WizardOverall = "green" | "attention" | "blocked";

/**
 * The overall verdict (INV-15, honest): `green` only when every step
 * passed; `attention` when nothing failed but something was skipped;
 * `blocked` when any step failed.
 */
export function overallStatus(state: WizardState): WizardOverall {
  const recorded = WIZARD_STEP_IDS.map((id) => state.outcomes[id]).filter(
    (outcome): outcome is StepOutcome => outcome !== undefined,
  );
  if (recorded.some((outcome) => outcome.status === "fail")) return "blocked";
  if (
    recorded.length < WIZARD_STEP_IDS.length ||
    recorded.some((outcome) => outcome.status === "skip")
  ) {
    return "attention";
  }
  return "green";
}

/**
 * Runs (or re-runs — M103 A2) one step and returns the updated state.
 * The step's outcome replaces any previous one; all other outcomes are
 * preserved.
 */
export async function runStep(
  id: WizardStepId,
  deps: WizardDeps,
  state: WizardState,
): Promise<WizardState> {
  const atMs = deps.nowMs();
  const result = await STEP_RUNNERS[id](deps, atMs);
  return {
    ...state,
    updatedAtMs: atMs,
    outcomes: { ...state.outcomes, [id]: result },
  };
}

/** Records an explicit skip (T2; honest, INV-15 — never renders as green). */
export function skipStep(
  id: WizardStepId,
  state: WizardState,
  atMs: number,
): WizardState {
  return {
    ...state,
    updatedAtMs: atMs,
    outcomes: {
      ...state.outcomes,
      [id]: {
        status: "skip",
        detail: i18n._({ id: "wizardSkipped", message: "skipped by the user" }),
        data: {},
        atMs,
      },
    },
  };
}
