# Accessibility audit protocol

M120 T1/T3 (`docs/milestones/M120.md`): the manual half of the
accessibility audit — the scripted half is
`packages/swift-client/Tests/BraidUITests/AccessibilityPresentationTests.swift`,
which pins the status vocabulary (shape + text, never color alone) and the
WCAG AA contrast bar over the exact design-token RGB in both palettes.
This document is the checklist a human (or a scripted VoiceOver session)
walks per app surface, and the acceptance bar every new surface must meet
before it ships.

## Scope

Every user-facing surface of the native app and its extensions:

| Surface | Source | Notes |
|---|---|---|
| Cockpit window | `apps/ContextBraid/ContextBraid/CockpitView.swift` | outline, filters, detail pane, cheat sheet |
| Menu bar | `apps/ContextBraid/ContextBraid/MenuBarView.swift` | status header, attention queue, controls |
| Command palette | `apps/ContextBraid/ContextBraid/PaletteView.swift` | search, results, preview |
| Settings window | `apps/ContextBraid/ContextBraid/SettingsView.swift` | every pane (general, notifications, shortcuts, permissions) |
| Shortcuts pane | `apps/ContextBraid/ContextBraid/ShortcutsView.swift` | recorder rows, conflict banners |
| Session detail | `apps/ContextBraid/ContextBraid/SessionDetailView.swift` | header, timeline, artifacts, actions |
| Permissions center | `apps/ContextBraid/ContextBraid/PermissionsView.swift` | per-permission cards, grant flow |
| Onboarding flow | `apps/ContextBraid/ContextBraid/OnboardingView.swift` | step sidebar, every pane, summary |
| Debug dashboard | `packages/swift-client/Sources/BraidUI/DebugDashboardView.swift` | diagnostics surface (still labeled) |
| Widgets | `apps/ContextBraid/Widgets/BraidWidgetViews.swift` | small/medium/large glances, intents |
| Quick Look preview | `packages/swift-client/Sources/BraidUI/ArtifactPreviewView.swift` | artifact outline + safety summary |

## The per-surface walk (T1)

For each surface, run through this list with VoiceOver (⌘F5) and the
Accessibility Inspector ("Audit" tab) and record the result in the PR:

1. **Keyboard-only pass (A2).** Unplug the mouse: every action is
   reachable in focus order (Tab/arrows), no keyboard traps, the escape
   paths (Esc, Cancel) work. The cockpit's full map is on ⌘/ (the cheat
   sheet); the palette and the cockpit obey the arrow/⏎ model.
2. **VoiceOver pass.** Every control reads a meaningful label (no bare
   "button", no key-code shorthand), every row reads its state ("Session
   X, working"), decorative glyphs are silent, headers read as headers
   (rotor navigation lands on the sections), and the empty/error states
   read their guidance sentence.
3. **Non-color pass (T2/A2).** Screenshot the surface; with the tint
   information mentally removed, every status is still identifiable from
   the shape + word pair the row renders (the cockpit status words, the
   widget state words, the badge texts). The one vocabulary lives in
   `AccessibilityPresentation.statusIndicator(status:)` — a new status
   joins it there, never as a bare color.
4. **Contrast pass.** The scripted audit covers the fixed palette pairs;
   eyeball anything the pairs list does not carry yet (new tint on a new
   background) and add the pair to
   `testEveryTextBackgroundPairMeetsWCAGAA` so it stays enforced. Body
   text and status text clear 4.5:1; large display glyphs clear 3:1.
5. **Display-settings pass.** With System Settings → Accessibility:
   - **Reduce Motion** on: no animation runs (the one attention
     transition resolves to nil; sheets are system-provided).
   - **Reduce Transparency** on: no material is introduced; surfaces
     stay opaque fills.
   - **Increase Contrast** on: the alert/accent tints swap to the
     raised-contrast variants (`BraidDesign.alertColor`/`accentColor`)
     and the selection cue (chip border) turns on.
   - **Differentiate Without Color** on: the selection cue turns on;
     selected state never rides the tint alone.
6. **Text scaling.** The window stays usable at the largest standard
   text size; nothing clips to unreadable (the outline truncates with
   the full text in the tooltip/VoiceOver, INV-05).

## The status vocabulary (the non-color contract)

The app renders exactly one vocabulary for agent status, in
`packages/swift-client/Sources/BraidUI/AccessibilityPresentation.swift`
— every entry is a distinct shape (SF Symbol) **and** a distinct word:

| Status | Symbol | Word |
|---|---|---|
| needs_attention | exclamationmark.circle | needs attention |
| working | gearshape | working |
| completed | checkmark.circle | completed |
| idle | moon | idle |
| live | bolt.fill | live |
| stale | clock.badge.exclamationmark | stale |
| unknown | questionmark.circle | unknown |
| blind | eye.slash | blind |
| archived | archivebox | archived |
| failing (CI) | xmark.octagon.fill | CI failed |
| muted | bell.slash | muted |

INV-15 lives here: `stale`, `unknown`, `blind` and `idle` are four
distinct entries — a reader who cannot use color still never sees one
state silently presented as another. Widgets render the same words via
the `widget.a11y.state.*` catalog keys.

## Automated checks (T3)

- `swift test --package-path packages/swift-client` — the
  `AccessibilityPresentationTests` suite: vocabulary distinctness, the
  total mapping (unknown degrades honestly), the cockpit rows carrying
  the visible status word, the four adaptation decisions, and the
  contrast audit over both palettes. CI runs it on the macOS leg.
- `docs-lint` / the invariant citations keep mapping (AGENTS.md §4).
- The manual walk above is recorded per surface in the milestone PR;
  the first full walk is M120's, then every new surface adds its row.

## Failure bar

A finding is **critical** when an action is unreachable by keyboard or
VoiceOver, a state is presented as a different state (INV-15), or a
text/background pair drops below the WCAG AA bar. Zero critical findings
is the M120 A1 bar; regressions are release blockers, not backlog.
