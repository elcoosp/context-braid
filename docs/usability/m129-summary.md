# M129 research summary — first pass

> The T3 deliverable of [M129](../milestones/M129.md): a short, honest
> research summary. This is the **first pass** — the expert heuristic
> evaluations and the fixes they produced, plus the study kit the
> moderated sessions will use. It is explicitly not the full study: no
> SUS scores and no task-success numbers exist yet, because those
> numbers can only come from real sessions (8–12 developers), and none
> have run.

## What ran, and by which method

| Leg | Method | Status |
|---|---|---|
| Fix pass, round 1 | Expert heuristic evaluation of the popup, the CLI surface and the onboarding seam against Nielsen's heuristics + the repo's honesty rules (INV-15, M125 catalogue) | **Done** — 5 findings in [`findings.toml`](findings.toml), 3 fixed with tests |
| Fix pass, round 2 | The same method over the surfaces round 1 did not cover: the options page (`settings`) and the Raycast setup wizard (`raycast`) | **Done** — 6 more findings, 5 fixed with tests, 1 scheduled to the owning gate |
| Fix pass, round 3 (slice 3) | The same method over the raycast command surfaces: the cockpit, the menu bar, the agent inbox, the artifacts command, the no-view commands | **Done** — 6 more findings (U-012…U-017), all fixed with tests through the real rendered-command seam |
| Fix-pass close-out (slice 4) | The two machine-fixable scheduled rows (U-004, U-011) fixed with tests; the man pages regenerated | **Done** — the ledger stands at sixteen fixed, one scheduled |
| Instrument | SUS + task-success scoring engine, findings-ledger validator (`braid research sus|tasks|findings`) | **Done** — tests + bench pin the arithmetic; the CLI is the moderator's seam |
| Moderator kit executable (slice 5) | The seed step (`scripts/usability/seed-session-state.sh`), the published ASP reference helpers (`examples/asp/` — the M54 T1/T2 nouns that were still missing), the intake templates and the task-id vocabulary | **Done** — the protocol's §runbook is now executable end-to-end and pinned by tests through the real binary and a real daemon |
| Moderated sessions | 8–12 developers, the protocol's three tasks, SUS + task success | **Not run** — needs participants; the protocol is ready and its start states are machine-provisionable |
| Re-test against the plan bars (A1) | The moderated sessions' numbers | **Not run** — blocked by the leg above |

## What the round-1 heuristic pass found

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

Two more findings were tracked, not fixed (U-004 since closed — slice 4):

- **U-004 (S4, CLI)** — the daemon-only `--socket` flag renders on
  `braid research --help`; the per-surface flag policy slice 4 shipped
  closed it (the ledger row is `fixed`, owner M129).
- **U-005 (S3, onboarding)** — the "<5 min to first notification"
  stopwatch run (M119 A1's deferred manual leg) is now scripted in the
  protocol but needs its human run; owned by M130.

## What the round-2 heuristic pass found

Round 2 reviewed the surfaces round 1 left out, with the same evidence
rules. The options page (the `settings` surface — M44, M42, M36, M122
and M52 own its sections) carried the round-1 violation classes over
almost unchanged, which is exactly the pattern a fix pass exists to
stop:

- **U-006 (S2)** — the per-platform toggles (M42 T3) flipped
  optimistically and fired fire-and-forget: a denied permission request
  or a thrown failure left the switch presented as applied with no
  notice. Now the shared `toggleOutcome` decision reverts the flip and
  the failure names itself (`optionsPermissionDenied` on a denial,
  `optionsActionFailed` otherwise).
- **U-007 (S3)** — "Copy diagnostics" was the U-001 class verbatim on
  the sibling surface, and the handler threw outright when the clipboard
  API was absent. Now it rides the popup's `copyText` + `copyFeedback`
  seams, so a rejected write names itself on the notice line.
- **U-008 (S3)** — the Google AI Mode consent toggle snapped back
  silently on a denied prompt and leaked an unhandled rejection on a
  thrown failure. Now a denial says so (`optionsPermissionDenied`), a
  failure reverts with a notice, and success keeps the granted state as
  the source of truth.
- **U-009 (S3)** — the language override (M122 A2) persisted the choice
  and re-rendered nothing: the page read as broken until a reload. Now
  it applies immediately through the shared `localeSwitchOutcome`
  decision, and a save that did not take reverts the select to the
  stored override instead of presenting the choice as applied.
- **U-010 (S4)** — the private-API consent toggles (M36 T3/A3) swallowed
  storage failures. Same revert-and-notice path as the platform toggles.

All five are pinned by
`packages/extension/tests/unit/m129_settings_feedback.test.ts` — the
decision helpers plus per-locale coverage for the two new strings
(`optionsActionFailed`, `optionsPermissionDenied`) in all 14 locales.
One finding on the Raycast surface was tracked, not fixed (since closed
— slice 4):

- **U-011 (S4, raycast)** — the setup wizard swallowed `saveWizardState`
  failures, silently discarding step progress on the next launch; slice 4
  shipped the honest persistence decision with its localized failure
  toast in all 14 locales (the ledger row is `fixed`, owner M129).

## What the round-3 heuristic pass found

Round 3 reviewed the raycast command surfaces the earlier rounds did not
cover, with the same evidence rules. The headline finding is structural:

- **U-012 (S2)** — the artifacts command's 'Copy stored path' and 'Reveal
  in Finder' actions were dead (`onAction` props the Raycast actions drop;
  a handler referencing an unimported `artifactPath`), and the package had
  no `typecheck` script, so `pnpm -r typecheck` skipped it while CI's raw
  `tsc` step — never yet executed on this unmerged tree — would fail. Fixed
  with the proper wiring, the import, an `entries` guard and the typecheck
  script; the five hidden tsc errors are now visible and green.
- **U-013 (S2)** — the agent inbox's jump action showed a hardcoded
  SUCCESS toast while doing nothing (`void index;`). Now it drives the
  real v1 `jump_next_alert` seam with honest feedback.
- **U-014 (S3)** — `jump-alert` had no failure path (raw crash UI); now it
  carries the coded failure toast its siblings have.
- **U-015 (S3)** — rejected clipboard writes vanished on four sites
  (cockpit empty states, menu bar, pin-tab); now they name themselves
  through the shared `copyWithFeedback` decision, pinned by the testkit's
  new failing-clipboard switch.
- **U-016 (S3)** — the cockpit swallowed `config.set` failures while
  Raycast's preferences UI presented the settings as chosen; now the coded
  failure surfaces.
- **U-017 (S4)** — `runDaemonAction`'s failure toast carried raw error
  text; now the coded catalogue line.

The round also backfilled the artifacts command's 19 UI strings into all
14 locales (a pre-existing `check:sync` red: the M139 train shipped the
English catalog only) and translated the four new round-3 strings, so the
locale gate is green for the first time at this tree.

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
- The heuristic evaluations are one expert reviewer's passes over the
  code surfaces; they cannot see the friction only a first-run user
  hits. That is what the protocol's sessions are for.
- The "top 15 issues" bar in T2 is served by evidence, not by a quota:
  seventeen findings exist because seventeen real, evidenced issues were
  found across three evaluation rounds (plus slice 4 closing the two
  machine-fixable scheduled rows). Manufacturing findings to reach a
  count would be the same dishonesty as manufacturing SUS scores.

## Slice 4 (fix-pass close-out)

The two machine-fixable rows the rounds had to schedule are fixed with
tests: U-004 — the `braid` CLI's `--socket` override lost its `global`
spread and is now declared exactly on the surfaces that talk to the
daemon (the local-only help texts and completions stop advertising it,
and passing it there is an honest exit 2); U-011 — the Raycast setup
wizard's `persist` now runs the honest persistence decision
(revert-to-stored + a localized failure toast in all 14 locales) instead
of swallowing `saveWizardState` rejections. The ledger stands at sixteen
fixed, one scheduled (U-005, the human stopwatch run).

## Slice 5 (the moderator kit made executable)

The study kit's remaining machine-side gap: the protocol claimed "the
recruiting screen, script and measures are ready", but the session
script's start states had no provisioning step and the measures had no
intake artifacts — a moderator would have had to invent both. Slice 5
closes that gap through the real seams, everything pinned by tests
through the real binary against a real daemon
(`crates/braid-cli/tests/usability_seed.rs`, `…/asp_examples.rs`,
`…/research_cli.rs`):

- **The seed step** — `scripts/usability/seed-session-state.sh` provisions
  the protocol's T2/T3 start states (three ASP sessions, exactly one
  `needs_attention`; the study repo pinned) through `braid agent report`
  and `braid repos add`, then verifies what the cockpit actually shows
  before exiting 0 — and fails closed when the daemon is absent, unlike
  the helpers' silent no-op.
- **The published ASP reference helpers** — `examples/asp/asp-report.sh`,
  `asp-report.py`, `asp-report.js` are the M54 T1/T2 nouns ("examples in
  bash/Python/Node"; "shell helpers that become no-ops when the daemon is
  absent") that `docs/asp.md` §6 always promised but the tree never
  carried. The Python and Node twins speak protocol v2 natively (stdlib
  only): `session.open` handshake, then `asp.report`.
- **The intake artifacts** — `docs/usability/sus-roster.template.json` and
  `docs/usability/task-log.template.json` are the moderator's envelopes;
  as shipped they are honestly empty and the real binary refuses them
  (`no participants` / `no records`), so an unfilled template can never be
  mistaken for a report.
- **The task-id vocabulary** — the protocol's session script assigns
  exactly three task ids (`setup`, `find-attention`, `apply-result`);
  `braid_model::research::PROTOCOL_TASKS` now pins them and
  `braid research tasks` fails closed on anything else, so a moderator
  typo can never open a phantom task row and skew the ≥ 90 % fold. The
  task fold also gained its bench (`tasks/log-study`).
- **The runbook** — `protocol.md` gained §"Running a session": seed,
  report ad-hoc through the helpers, record into the envelopes, fold and
  read the A1 verdict.

## Next

1. Run the moderated sessions per [`protocol.md`](protocol.md) §"Running
   a session" (8–12 developers; the recruiting screen, script, measures
   and start-state seeder are ready) — U-005's stopwatch measurement rides
   the same sessions.
2. Fold the results with `braid research sus` / `tasks`; update this
   summary with the measured numbers and the re-test verdict against the
   A1 bars.
3. Close the ledger's last open row; feed the remaining findings into
   M130's gate checklist.
