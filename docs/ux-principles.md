# ContextBraid UX principles

The one-page design constitution for the native app and every other
front-end (M89 T4). The ROADMAP §2 product principles are the law; these
five principles are how a view, an interaction or a notification is
judged in review. The ADR that decides the app's architecture lives in
[`adr/0020-native-app-architecture.md`](adr/0020-native-app-architecture.md);
the invariants registry (ROADMAP §12) is the enforcement side of the
same ideas.

## Calm

The cockpit is mission control, not a firehose: it never competes with
the work the user is actually doing. Attention is a budget — at most one
notification-worthy moment per turn (INV-14), routed through the policy
engine (M110) so "needs help" surfaces and everything else waits in the
inbox (M116). Motion is feedback, not decoration (M124); badges and
sounds are earned, not ambient. If a state does not need the user yet,
the UI does not say it louder than necessary.

## Fast

Perceived speed is a feature with budgets, not a hope (INV-16): popover
open < 100 ms, cold start < 500 ms, UI updates < 100 ms behind a state
change, `dashboard.get` served from immutable snapshots in < 1 ms
(M11/M27). Interactions are optimistic where the protocol allows (M102)
and honest about the few places they cannot be. Idle cost is ≈ 0 — no
polling loops in any client; live updates ride subscription deltas (M8)
and the event stream (M199). A slow path must say so; it must never
freeze the window pretending otherwise.

## Keyboard-first

Every action is reachable without a mouse: the palette (M94) and
Raycast's muscle memory (⌘-actions, M101–M105) are the same mental
model, shortcuts are customizable (M98) and discoverable in a cheat
sheet (M127). Focus is never trapped or stolen; Escape always
de-escalates. Keyboard paths are tested as first-class citizens
alongside VoiceOver (M120), not derived from the pointer path afterwards.

## Honest about state

Live, stale, unknown and blind are four different states and the UI
never confuses them (INV-15, M38): a workspace whose adapter cannot read
the page says blind, not idle; forge data carries its freshness
(`Freshness{live, stale(since), unavailable}` — M88); reconnecting
clients show the gap instead of freezing the last snapshot. Unknown is
never rendered as "all good", and degraded modes name what is missing
(M88, M125). The user should be able to point at any pixel and get a
truthful answer to "how fresh is this?".

## Zero surprise network

No request leaves the machine without the user having configured,
initiated or consented to it (INV-08): forges, drop endpoints, the
adapter-registry fetch and updater feeds are the entire egress list, and
the egress test proves it. Diagnostics are user-initiated and
user-reviewed (D-09); nothing is "phoned home" for analytics — there is
no home. The data inventory (PRIVACY.md) is the contract the UI presents
verbatim: if a screen needs a new destination, the inventory updates in
the same PR, and the privacy audit (M163) re-checks the promise end to
end.
