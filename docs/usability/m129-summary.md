# M129 research summary — first pass

> The T3 deliverable of [M129](../milestones/M129.md): a short, honest
> research summary. This is the **first pass** — the expert heuristic
> evaluation and the fix it produced, plus the study kit the moderated
> sessions will use. It is explicitly not the full study: no SUS scores
> and no task-success numbers exist yet, because those numbers can only
> come from real sessions (8–12 developers), and none have run.

## What ran, and by which method

| Leg | Method | Status |
|---|---|---|
| Fix pass | Expert heuristic evaluation of the shipped surfaces against Nielsen's heuristics + the repo's honesty rules (INV-15, M125 catalogue) | **Done** — 5 findings in [`findings.toml`](findings.toml), 3 fixed with tests |
| Instrument | SUS + task-success scoring engine, findings-ledger validator (`braid research sus|tasks|findings`) | **Done** — tests + bench pin the arithmetic; the CLI is the moderator's seam |
| Moderated sessions | 8–12 developers, the protocol's three tasks, SUS + task success | **Not run** — needs participants; the protocol is ready |
| Re-test against the plan bars (A1) | The moderated sessions' numbers | **Not run** — blocked by the leg above |

## What the heuristic pass found

The review focused on the surfaces the plan's dependency rows own —
the popup (M52), the honest states (M125), the onboarding (M119), the
CLI (M19) — and every finding cites its evidence in
[`findings.toml`](findings.toml). Three S2/S3 issues on the popup were
fixed in this pass, each pinned by tests
(`packages/extension/tests/unit/m129_popup_feedback.test.ts`):

- **Copy actions failed silently** — a rejected clipboard write showed
  nothing. Now the failure names itself on the shared notice line.
- **Quick toggles lied on failure** — a rejected send left the switch
  flipped while the setting never applied (an INV-15 violation). Now the
  switch reverts to the pre-change value and the notice explains.
- **"Pin to repo…" gave no acknowledgement** — the queued reply was
  dropped. Now the button honestly says the request was sent (the daemon
  still has to answer) and cannot double-fire.

Two more findings are tracked, not fixed:

- **U-004 (S4, CLI)** — the daemon-only `--socket` flag renders on
  `braid research --help`; a per-surface flag policy is needed, owned by
  M130.
- **U-005 (S3, onboarding)** — the "<5 min to first notification"
  stopwatch run (M119 A1's deferred manual leg) is now scripted in the
  protocol but needs its human run; owned by M130.

## What the instrument guarantees

The scoring engine implements the standard Brooke (1996) SUS arithmetic
with the plan's ≥ 80 bar decided by an exact integer comparison, the
task log folds into per-task completion rates with the ≥ 90 % bar
likewise exact, and the findings ledger fails closed on any vocabulary,
evidence-path or owner violation (`braid research findings` validates
the shipped ledger in CI through the real CLI binary).

## What this summary does not claim

- No SUS score, no task-success rate, no "users found it easy" — the
  moderated sessions have not run, and inventing the numbers would be
  the one dishonest thing the instrument could do.
- The heuristic evaluation is one expert reviewer's pass over the code
  surfaces; it cannot see the friction only a first-run user hits. That
  is what the protocol's sessions are for.

## Next

1. Run the moderated sessions per [`protocol.md`](protocol.md) (8–12
   developers; the recruiting screen, script and measures are ready).
2. Fold the results with `braid research sus` / `tasks`; update this
   summary with the measured numbers and the re-test verdict against the
   A1 bars.
3. Close or re-schedule the ledger's open rows; feed the remaining
   findings into M130's gate checklist.
