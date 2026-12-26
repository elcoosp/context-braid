/**
 * M129 slice 4 example — the wizard's honest persistence decision (U-011,
 * `docs/usability/findings.toml`).
 *
 * Runs the `wizardPersistOutcome` decision the way the setup-wizard command
 * drives it: a step result is saved through `trySaveWizardState` against a
 * store that accepts it (the presentation keeps the new state), then against
 * a store that refuses the write (the presentation reverts to the last state
 * actually stored, so the wizard never shows progress the next launch would
 * not have — INV-15).
 *
 * Run from the repository root:
 *
 *     pnpm --filter context-braid-raycast run example:wizard-persistence
 * (or `node --experimental-strip-types packages/raycast/examples/wizard-persistence.mts`)
 */
import {
  WIZARD_STATE_KEY,
  emptyWizardState,
  trySaveWizardState,
  wizardPersistOutcome,
  skipStep,
  type KeyValueStore,
  type WizardState,
} from "../src/lib/setupWizard.ts";

function store(accepts: boolean): KeyValueStore {
  return {
    async get() {
      return null;
    },
    async set(_key, _value) {
      if (!accepts) {
        throw new Error("EIO: the store refused the write (simulated)");
      }
    },
  };
}

/** Presents the decided state the command would render (INV-15 honest
 * state: the presented outcomes are the persisted ones). */
function present(outcome: {
  state: WizardState;
  persisted: boolean;
}): string {
  const steps = Object.entries(outcome.state.outcomes)
    .map(([id, o]) => `${id}=${o?.status}`)
    .join(" ") || "no steps recorded";
  return outcome.persisted
    ? `persisted — presenting: ${steps}`
    : `refused — reverted to stored: ${steps} (failure toast shown)`;
}

const previous = emptyWizardState(1_000);
const next = skipStep("engine", previous, 2_000);

for (const [label, accepts] of [
  ["a store that accepts", true],
  ["a store that refuses", false],
] as const) {
  const kv = store(accepts);
  const persisted = await trySaveWizardState(kv, next);
  const outcome = wizardPersistOutcome(previous, next, persisted);
  console.log(`${label}: trySaveWizardState(${WIZARD_STATE_KEY}) →`);
  console.log(`  ${present(outcome)}`);
}
