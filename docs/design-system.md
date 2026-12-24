# Design system (M123)

The coherent design language: one tokens file generates the Swift and TS
constants, one glyph vocabulary renders every status on every surface, and
the lint keeps ad-hoc colors out of UI code (A1) — so the native menu bar,
Raycast, the notifications/app rows and the widgets cannot disagree (A2).

## The single source: `design/tokens.json`

Everything visual that is *data* lives in `design/tokens.json` (schema 1):

| Section | Contents |
|---|---|
| `color.appearances` | `dark` / `light` palettes: `background`, `surface`, `primaryText`, `secondaryText` |
| `color.semantic` | the five status tints — `attention`, `working`, `ready`, `warning`, `neutral` — each with `dark`, `light`, `highContrastDark`, `highContrastLight` variants |
| `typography` | the debug-surface monospaced font data |
| `spacing` | `cardSpacing` (12), `cornerRadius` (10) |
| `status.session` | the 12-status vocabulary (the M120 words + M37 `degraded`): SF Symbol, Raycast icon, semantic color, accessibility word |
| `status.menuBar` | the 6 app-level `MenuBarIconState` glyphs |
| `illustration` | the flat-geometric style, squircle corner family, 24 px grid |
| `appIcons` | the main/cockpit/cycle/alert family pinned to `docs/icons/*.png` |

## The generated constants (T2)

`pnpm run design:sync` renders two files; never edit them by hand:

- `packages/swift-client/Sources/BraidDesign/GeneratedTokens.swift` — the
  `BraidDesign` palette (the brand names `coral`/`cyan` stay as aliases of
  `attention`/`working`), spacing, the M120 audit RGB twins and the
  `BraidStatusGlyph` tables with `sessionGlyph(for:)` /
  `menuBarGlyph(forKey:)`.
- `packages/raycast/src/designTokens.gen.ts` — `SESSION_GLYPHS`,
  `MENU_BAR_GLYPHS`, the canonical lists and the `sessionGlyph()` lookup.

`GeneratedTokensTests.swift` reads `design/tokens.json` in `swift test` and
fails the macOS CI leg if either side drifts; `scripts/design/check.mjs`
runs the same gate on Node.

## The gates (A1/A2)

`pnpm run design:check` (CI `js` job, `just design-check`):

1. **Drift** — the committed generated files match a fresh render.
2. **A1 lint** — no hex literals or ad-hoc status palette in TS UI code;
   no `Color(red:)`, no literal status `systemName:` and no
   `.foregroundStyle(.<system>)` status tint in the app/UI/widget Swift
   outside the design layer and the chrome allowlist (onboarding,
   permissions, shortcuts, per-empty-state icons — tracked for adoption in
   M124+).
3. **A2 parity** — the four surfaces resolve through the shared tables.
4. **Contrast** — status tints ≥ 3:1 (WCAG 1.4.11) and text pairs ≥ 4.5:1
   (WCAG 1.4.3) in both appearances over the exact token hexes.

## Status glyph table (canonical)

| Status | SF Symbol | Raycast | Tint | Word |
|---|---|---|---|---|
| needs_attention | `exclamationmark.circle` | ExclamationMark | coral / Red | needs attention |
| working | `gearshape` | Gear | cyan / Blue | working |
| completed | `checkmark.circle` | CheckCircle | ready / Green | completed |
| idle | `moon` | Moon | neutral / SecondaryText | idle |
| live | `bolt.fill` | Bolt | cyan / Blue | live |
| stale | `clock.badge.exclamationmark` | Clock | amber / Orange | stale |
| degraded | `exclamationmark.triangle` | Warning | amber / Orange | degraded |
| unknown | `questionmark.circle` | QuestionMark | neutral / SecondaryText | unknown |
| blind | `eye.slash` | EyeSlash | amber / Orange | blind |
| archived | `archivebox` | Archive | neutral / SecondaryText | archived |
| failing | `xmark.octagon.fill` | Warning | coral / Red | CI failed |
| muted | `bell.slash` | BellDisabled | neutral / SecondaryText | muted |

The menu-bar app states (idle/working/needsAttention/completed/paused/
disconnected) live in the same file; `working` keeps the bolt (live
activity per INV-15's color rule), `attention` shares the coral.

## Palette decisions

- The dark palette is what ships: brand `#0D1628` ground, coral `#FF6B5C`
  (attention), cyan `#53C2D8` (working), plus `ready` `#32D74B` and
  `warning` `#FF9F0A` (Apple dark-mode system green/orange — new tokens).
- The light palette was chosen against the 4.5:1 text bar (attention
  `#C93A2E`, working `#0B7285`, ready `#1B7F3B`, warning `#B85C00` on
  `#F5F6F8`); ratios are asserted in `check.mjs`. Light-variant *adoption*
  in views ships with M124; the Increase Contrast swap is the M120
  `alertColor`/`accentColor` resolvers.
- **Tinted** appearance needs no separate palette: the menu bar renders SF
  Symbols hierarchically, so the system monochrome wash carries the same
  shapes.
- Raycast's fixed palette has no cyan; the tokens pin the platform mapping
  explicitly (working→Blue, attention→Red) so both surfaces remain
  convergent by construction, not by hope.

## Illustration & app icon family

Illustrations are flat geometry on the obsidian ground, single-weight
strokes, the squircle corner family, 24 px grid. The app icon family
(main / cockpit / cycle / alert) is pinned to `docs/icons/*.png` — the
existing AGENTS.md §7 single source of truth; `check.mjs` asserts the
files exist. Screenshots of the themed surfaces ship with the store
capture flow (`scripts/capture-store-screenshots.sh`, macOS-only).
