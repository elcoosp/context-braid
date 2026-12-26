# M129 usability-study protocol

> The instrument behind [M129](../milestones/M129.md) — "Usability study
> and fix pass" (T1: recruit 8–12 developers and run task-based sessions;
> T2: synthesize findings, prioritize, fix the top issues, re-test; T3:
> publish a short anonymized research summary). This document is the
> study kit: recruiting screen, session script, measures and the ledger
> conventions. It exists so the moderated sessions can run as designed —
> and so the parts that do not need humans (scoring, ledger hygiene, the
> fix pass) are machine-checked instead of promised.

## Method

Two methods, honestly labeled:

1. **Expert heuristic evaluation (delivered in the M129 fix pass, three
   rounds).** The codebase surfaces were reviewed against Nielsen's ten
   usability heuristics plus the repo's own honesty rules (INV-15 honest
   state, M125's states catalogue). Round 1 covered the popup, the CLI
   surface and the onboarding seam; round 2 covered the options page
   (`settings`) and the Raycast setup wizard (`raycast`); round 3 (slice 3)
   covered the remaining raycast command surfaces — the cockpit, the menu
   bar, the agent inbox, the artifacts command and the no-view commands. Every finding carries its evidence pointer and severity
   in [`findings.toml`](findings.toml). This method needs no
   participants, produces real fixes, and cannot measure SUS or task
   success — it is explicitly *not* a substitute for the user study.
2. **Moderated task-based sessions (instrumented here; not yet run).**
   8–12 developers, one moderator, 45–60 minutes each, over video or in
   person. The measurements come from the real sessions; nothing in this
   repository may stand in for them (no synthetic SUS scores, no
   invented participants).

## Recruiting screen

8–12 participants, varied on all three axes the product sits between:

- **Editors:** VS Code-family, JetBrains, Xcode, terminal editors (Neovim
  or Helix), at least two per bucket if possible.
- **Browsers:** Chrome-family, Firefox, Safari — at least one each.
- **Agents:** at least four different agent products across the roster,
  including one CLI agent and one browser-embedded agent.

Exclude anyone on the ContextBraid team or its review chain. Schedule
45–60 minutes each; compensate per the program's standing policy.

## Session script (45–60 min)

The three tasks mirror the plan's own flow (setup → find the agent
needing attention → apply the result). Think aloud; the moderator
interrupts only to unblock a terminal failure.

| # | Task | Start state | Success | Measured |
|---|---|---|---|---|
| T1 | Setup: install the extension, connect the daemon, get your first notification | Clean profile, installer + extension bundle on the desktop | The first notification fires | **Stopwatch from first click** (the M119 A1 run: target < 5 min); tap count |
| T2 | Find the agent that needs attention: "One of your agents is stuck and needs you — find it and open it" | Daemon seeded with 3 tabs, one `needs_attention` | The attention tab is focused | Seconds, assistant prompts, wrong turns |
| T3 | Apply the result: pin the matched repo from the popup and confirm the binding | The seeded repo visible in the cockpit | The repo pin is queued and the binding shows | Seconds, assistant prompts, wrong turns |

Wrap-up (10 min): the ten standard SUS items (below), read verbatim;
then the moderator asks "what almost went wrong?" and "what would you
remove?".

## The SUS instrument

Ten 5-point Likert items (1 = strongly disagree … 5 = strongly agree),
standard wording, alternating polarity:

1. I think that I would like to use this system frequently.
2. I found the system unnecessarily complex.
3. I thought the system was easy to use.
4. I think that I would need the support of a technical person to be able to use this system.
5. I found the various functions in this system were well integrated.
6. I thought there was too much inconsistency in this system.
7. I would imagine that most people would learn to use this system very quickly.
8. I found the system very cumbersome to use.
9. I felt very confident using the system.
10. I needed to learn a lot of things before I could get going with this system.

Scoring is the standard Brooke (1996) arithmetic — odd items contribute
`score − 1`, even items `5 − score`, sum × 2.5 — implemented in
`braid_model::research::score_sus` and exposed as
`braid research sus`. Responses are collected into the JSON shape
`{"participants": [{"participant": "p1", "answers": [5, 1, …]}]}`; the
report prints per-participant scores, the roster mean and the plan's
≥ 80 verdict. The task log folds through `braid research tasks`; the
plan's ≥ 90 % bar is decided by an exact integer comparison, never by
float rounding.

## The findings ledger

Findings — from either method — land in
[`findings.toml`](findings.toml) with a `U-nnn` id, a surface, a
heuristic id, the M0 severity vocabulary, a status of `fixed` |
`scheduled` | `open` and an owning milestone. The ledger is
machine-checked (`braid research findings`): unique ids, known
vocabularies, evidence paths that exist in the tree, owners that are
real milestone rows. Heuristic ids map to Nielsen's heuristics:

| id | Nielsen heuristic |
|---|---|
| `status-visibility` | Visibility of system status |
| `real-world-match` | Match between system and the real world |
| `user-control` | User control and freedom |
| `consistency` | Consistency and standards |
| `error-prevention` | Error prevention |
| `recognition` | Recognition rather than recall |
| `efficiency` | Flexibility and efficiency of use |
| `minimalism` | Aesthetic and minimalist design |
| `error-recovery` | Help users recognize, diagnose, and recover from errors |
| `help-docs` | Help and documentation |

Surfaces: `onboarding`, `cockpit`, `menu-bar`, `settings`,
`permissions-center`, `extension-popup`, `raycast`, `cli`, `daemon`,
`docs`.

## Anonymization

Participants are `p1…p12` codes end to end. Session notes keep the code,
the editor/browser/agent buckets and the measurements — no names, no
employers, no URLs typed during the session. The published summary
([`m129-summary.md`](m129-summary.md)) aggregates only; verbatim quotes
are paraphrased or dropped. Nothing leaves the machine (INV-08): no
recording service, no analytics.

## Acceptance criteria this kit serves

- **M129 A1** — "Task success ≥ 90 % and SUS ≥ 80 after the fix pass."
  Measured only by the moderated sessions' re-test; the CLI reports the
  verdict against the plan bars.
- **M129 A2** — "Top issues are tracked and closed or scheduled." The
  ledger is the tracking; the validator keeps it honest.
