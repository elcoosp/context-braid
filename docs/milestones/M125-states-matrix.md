# M125 — the empty / loading / error / permission-denied states catalogue

> **A1** (`docs/milestones/M125.md`): "A matrix document shows 100 % of
> screen/state combinations covered." Every row cites the derivation
> (file:symbol), the rendered copy, the primary remedy, the docs link and
> the test that forces the state. INV-15 (honest state) holds everywhere:
> unknown is never idle, failure is never absence.

Remedy vocabulary (`packages/swift-client/Sources/BraidUI/StateRemedy.swift`):
`reconnect` re-runs the surface's start; `copyReposAdd` puts
`braid repos add /path/to/repo` on the clipboard; `clearSearchAndFilters`
clears the surface's own query knobs; `refresh` re-reads the describe;
`docsLinkOnly` surfaces link to this catalogue. Every state — with or
without an in-surface action — carries the **states-catalogue link**.

| Surface | State | Derivation | Remedy | Forced by |
|---|---|---|---|---|
| Cockpit (native) | `disconnected(reason)` | `BraidUI/CockpitState.swift` `CockpitEmptyState` | Reconnect + docs | `testCockpitEmptyStatesCarryRemedies`, `testEmptyAndFirstRunStatesAreReachable` |
| Cockpit | `loading` (skeleton) | same | docs link | `testSkeletonGeometryMatchesThePopulatedRowSlot` |
| Cockpit | `noRepos` | same | Copy `braid repos add` + docs | `testEmptyAndFirstRunStatesAreReachable` |
| Cockpit | `noSessions` | same | docs link | `testEmptyAndFirstRunStatesAreReachable` |
| Cockpit | `adaptersBlind` | same | docs link | `testArchivedSessionsHideAndBlindSessionsSurface` |
| Cockpit | `noMatches` | same | Clear Search & Filters + docs | `testCockpitEmptyStatesCarryRemedies` |
| Cockpit | action failure | `CockpitViewModel.lastError` + `CockpitToastOverlayView` | toast (M124) | `testFailedActionSurfacesTheError` |
| Session detail | `disconnected(reason)` | `BraidUI/SessionDetailState.swift` | Reconnect + docs | `testSessionDetailStatesCarryRemedies`, `testUnknownSessionRendersHonestAbsence` |
| Session detail | `unknownSession` | same | docs link | `testUnknownSessionIsHonestAbsence` |
| Session detail | apply failure | `SessionDetailViewModel.lastError` | error bar | `testApplyFailureSurfaces` |
| Palette | `disconnected` | `BraidUI/PaletteState.swift` | Reconnect + docs | `testPaletteStatesCarryRemedies` |
| Palette | `noData` | same | Copy `braid repos add` + docs | `testPaletteStatesCarryRemedies` |
| Palette | `noMatches` | same | Clear the Query + docs | `testPaletteStatesCarryRemedies` |
| Palette | silent `lastError` | `PaletteViewModel.lastError` (now rendered) | failure line | `testPaletteStatesCarryRemedies` |
| Menu bar (native) | `disconnected` | `BraidUI/MenuBarState.swift` `MenuBarIconState` | Reconnect section + docs | `testMenuBarIconStatesCarryRemedies`, `testAllSixIconStatesAreReachable` |
| Settings | `connecting` | `SettingsView.connection` switch (split from failed) | progress + honest copy | `testDescribeFailureSurfacesHonestly` |
| Settings | `idle`/`failed` | same | Reconnect + docs link | `testMissingDescribeIsTheEmptyState` |
| Permissions center | empty/unanswered | `PermissionsView.emptyState` | Re-run probe + docs link | `testEmptyState`, `testUnseededDescribeIsHonestlyFailed` |
| Permissions center | denied/stale rows | `PermissionRow.deepLink` (M97) | per-row Grant button | `testAttentionListIsDeniedPlusStale` |
| Shortcuts pane | empty read | `ShortcutsView` `state.isEmpty` | Re-read + docs link | `testConflictedSaveIsRefusedBeforeTheWire` (save path; read path via the fake) |
| Widgets | no data / paused / stale | `BraidWidgets` + `Widgets/Localizable.xcstrings` | localized banners | `WidgetSnapshotTests` (fold) |
| Raycast cockpit | daemon missing/stopped, no repos/sessions, permissions, connecting, recovering | `view-model/emptyStates.ts` + `components/EmptyState.tsx` | install/retry/copy/pair actions | `empty-state.test.tsx`, `emptyStates.test.ts` |
| Raycast pin-tab | fetch failure | `components/FailureState.tsx` (M125) | coded failure + Retry + cockpit + docs | `m125-fetch-states.test.tsx` |
| Raycast pin-tab | no repos / no tabs | `pin-tab.tsx` (M125) | explained empty views | `m125-fetch-states.test.tsx` |
| Raycast agent-inbox | fetch failure vs empty | `agent-inbox.tsx` (M125) | FailureState vs "Nothing needs you" | `m125-fetch-states.test.tsx` |
| Raycast search-sessions | fetch failure / no sessions / no match | `search-sessions.tsx` (M125) | FailureState / no-sessions / no-match | `m125-fetch-states.test.tsx` |
| Raycast switch-workspace | fetch failure / no repos / no match | `switch-workspace.tsx` (M125) | FailureState / repos-add copy / no-match | `m125-fetch-states.test.tsx` |
| Raycast setup-wizard | step crash / doctor fix failure | `view-model/wizard.ts` `codedStepDetail` (M125) | coded toast + honest evidence line | `wizard.m125.test.ts` |
| Raycast cycle-project / show-logs | command failure | `lib/actionErrors.ts` `codedFailureDetail` (M125) | coded toast | `cycle-project.test.ts`, `show-logs.test.ts` |
| Raycast menu bar | live, zero repos | `view-model/menuBar.ts` `zeroReposNote` (M125) | explained section + copy action | `menu-bar.m125.test.ts`, `menu-bar.architecture.test.ts` |
| Raycast menu bar | action failure | `menuBarActionFailure` (M125) | coded HUD line | `menu-bar.m125.test.ts` |
| Extension popup | background unreachable | `entrypoints/popup/main.ts` (M125) | honest unreachable state + remedy notice | `m125_popup_states.test.ts` |
| Extension popup | action failure | notice line (M125) | localized failure copy | `m125_popup_states.test.ts` |
| Extension popup | unknown platform state | `popupViewModel.platformUnknown` (M125) | disabled toggle + explanation | `m125_popup_states.test.ts` |
| Extension options | failed log read | `entrypoints/options/main.ts` (M125) | honest failure notice | i18n parity (`i18n:check`) |

Not covered by an in-surface action (by design, `docsLinkOnly`): the
cockpit `loading` skeleton, `noSessions`, `adaptersBlind`; the session
detail `unknownSession`; the menu bar's five self-evident states. Their
remedy is the catalogue link — the honest absence of a local fix (A2).
