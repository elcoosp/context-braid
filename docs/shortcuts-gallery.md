# Shortcuts gallery — `braid://` URLs and App Intents (M99)

Everything ContextBraid can do from Shortcuts, Spotlight, Siri and any URL
source, with copy-ready examples. The scheme grammar is defined once in
`BraidURLAction` (`packages/swift-client/Sources/BraidUI/URLActions.swift`);
unknown hosts and malformed targets never route (INV-15), and the
state-changing routes ask for confirmation when they arrive from a URL —
a `braid://` link can be fired by any web page, so `open`, `mute` and
`artifact` always ask first (T1, INV-11/INV-12). App Intents run from
Shortcuts/Siri, which the user authored, and execute directly.

## The URL grammar

| Route | Action | Daemon seam | Confirmation |
|---|---|---|---|
| `braid://focus/<repo-name>` | Focus the repository's live agent tab, or its editor window | `dashboard.get` + `tab.focus` / `repo.open` | no |
| `braid://open/<abs-path>` | Open the repository in the favorite editor | `repo.open` (the daemon validates the path) | **yes** |
| `braid://mute/<repo-name>` | Arm the 8 h mute window | `repo.mute` | **yes** |
| `braid://jump` | Jump to the next agent alert | v1 `jump_next_alert` | no |
| `braid://cycle` | Cycle the active project's windows | v1 `cycle_project` | no |
| `braid://session/<id>` | Open the session detail window | `session.timeline` (in the window's own model) | no |
| `braid://settings/<pane>` | Open the settings window on a pane | none (in-app) | no |
| `braid://artifact/<id>` | Open the repository the artifact was captured from | `artifact.list` + `repo.open` | **yes** |

Validation rules (A2, pinned by `URLActionTests` including a seeded fuzz
loop): targets are bounded at 512 decoded bytes, control characters,
bidi-format scalars, the replacement character, `..` traversal and
relative `open` paths never parse; repository names carry no `/`;
artifact ids keep the generated `art-<sha12>-<slug>` charset; unknown
hosts are rejected.

## Copy-ready URLs

```
braid://focus/my-repo
braid://focus/my%20repo
braid://open/Users/dev/Repos/my-repo
braid://mute/my-repo
braid://jump
braid://cycle
braid://session/web%3Abrave%7Cdefault%7Ce619d2f8
braid://settings/shortcuts
braid://artifact/art-9f2c17a4b6d1-drop-inbox
```

## Shortcuts recipes (the gallery)

Each recipe is a Shortcuts action plus a parameter; all six M99 intents
are localized in the app's String Catalog (14 locales, A1).

1. **Morning briefing** — `Get Agent Status` → `Text` the returned
   summary → `Notification`. Reads live session, repository and
   attention counts (`dashboard.get`).
2. **Focus repo** — `Focus Repo` with the `Repository` entity picked
   from the live catalogue (`repo.list`); the intent focuses the bound
   agent tab, or the editor window when no tab is live.
3. **Focus by name** — `Focus Repo` with a typed repository name (the
   `Repo` parameter accepts any catalogue name).
4. **Mute after hours** — `Mute Repo` (8 h window) chained into a Time
   of Day automation at your day's end; `Pause ContextBraid` for the
   whole gate.
5. **Jump to the next alert** — `Jump to Next Alert`; the same v1 line
   the Raycast `jump-alert` verb and the M98 global hotkey send.
6. **Open an artifact's repository** — `Open Artifact` with the
   `art-…` id from the Drop inbox notification.

The Siri phrases (parameterless, `AppShortcuts.xcstrings`):
"Focus repo in ContextBraid", "Next agent alert in ContextBraid",
"ContextBraid status", "Pause ContextBraid". Repository and agent
session entities are Spotlight-indexed (`IndexedEntity`), so typing a
repo or session name in Spotlight jumps straight to the intent.

## Session and settings routes

The M95/M96 routes keep their grammars and behaviors:

- `braid://session/<id>` — the M95 session detail window (`SessionDeepLink`).
- `braid://settings/<pane>` — the M96 settings window
  (`SettingsDeepLink`); panes: `general`, `repositories`, `agentsSites`,
  `browsers`, `editorsTerminals`, `notifications`, `shortcuts`,
  `privacy`, `advanced`.

## Where the strings live

- Intent titles, descriptions, parameter and entity names, dialogs and
  the confirmation gate: `apps/ContextBraid/ContextBraid/Localizable.xcstrings`.
- Siri phrases and short titles: `apps/ContextBraid/ContextBraid/AppShortcuts.xcstrings`.
