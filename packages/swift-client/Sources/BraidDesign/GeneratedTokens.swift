//
// GeneratedTokens.swift — GENERATED from `design/tokens.json` by `scripts/design/sync.mjs`.
// DO NOT EDIT: run `pnpm run design:sync` after editing the tokens file.
//
// M123 T2 (`docs/milestones/M123.md`): one tokens file generates the
// Swift and TS constants (A1), so the native surfaces and Raycast render
// identical status glyphs (A2). Source of truth: M123 T2.
//

import SwiftUI

/// One status presentation: the SF Symbol shape, the semantic tint and
/// the accessibility word (M120 shape+word), generated from the tokens.
public struct BraidStatusGlyph: Equatable {
    public let symbol: String
    public let color: Color
    /// `nil` on the app-level menu-bar states (they carry no word).
    public let word: String?

    public init(symbol: String, color: Color, word: String?) {
        self.symbol = symbol
        self.color = color
        self.word = word
    }
}

public extension BraidDesign {
    // MARK: Palette (dark is the shipped appearance; the light and
    // increase-contrast variants ride the same audit math in
    // `ContrastTokens.swift` / `AccessibilityPresentationTests`).
    /// background (`#0D1628`, appearance dark).
    static let background = Color(red: 0x0D / 255.0, green: 0x16 / 255.0, blue: 0x28 / 255.0)
    /// surface (`#141F36`, appearance dark).
    static let surface = Color(red: 0x14 / 255.0, green: 0x1F / 255.0, blue: 0x36 / 255.0)
    /// primaryText (`#FFFFFF`, appearance dark).
    static let primaryText = Color(red: 0xFF / 255.0, green: 0xFF / 255.0, blue: 0xFF / 255.0)
    /// secondaryText (`#B8B8B8`, appearance dark).
    static let secondaryText = Color(red: 0xB8 / 255.0, green: 0xB8 / 255.0, blue: 0xB8 / 255.0)
    /// The brand coral. Demands attention (INV-15); raycast: Red.
    static let attention = Color(red: 0xFF / 255.0, green: 0x6B / 255.0, blue: 0x5C / 255.0)
    /// The Increase Contrast variant of attention (`#FF9A8B`).
    static let highContrastAttention = Color(red: 0xFF / 255.0, green: 0x9A / 255.0, blue: 0x8B / 255.0)
    /// The brand cyan: live activity. raycast: Blue.
    static let working = Color(red: 0x53 / 255.0, green: 0xC2 / 255.0, blue: 0xD8 / 255.0)
    /// The Increase Contrast variant of working (`#8CDCEB`).
    static let highContrastWorking = Color(red: 0x8C / 255.0, green: 0xDC / 255.0, blue: 0xEB / 255.0)
    /// Completed/ZIP-ready. raycast: Green.
    static let ready = Color(red: 0x32 / 255.0, green: 0xD7 / 255.0, blue: 0x4B / 255.0)
    /// The Increase Contrast variant of ready (`#32D74B`).
    static let highContrastReady = Color(red: 0x32 / 255.0, green: 0xD7 / 255.0, blue: 0x4B / 255.0)
    /// Stale, blind, degraded: readable-but-compromised states. raycast: Orange.
    static let warning = Color(red: 0xFF / 255.0, green: 0x9F / 255.0, blue: 0x0A / 255.0)
    /// The Increase Contrast variant of warning (`#FF9F0A`).
    static let highContrastWarning = Color(red: 0xFF / 255.0, green: 0x9F / 255.0, blue: 0x0A / 255.0)
    /// Idle, paused, muted, archived, unknown: no demand on the user. raycast: SecondaryText.
    static let neutral = Color(red: 0xB8 / 255.0, green: 0xB8 / 255.0, blue: 0xB8 / 255.0)
    /// The Increase Contrast variant of neutral (`#B8B8B8`).
    static let highContrastNeutral = Color(red: 0xB8 / 255.0, green: 0xB8 / 255.0, blue: 0xB8 / 255.0)
    /// The coral accent — the attention token (alerts, needs-attention).
    static let coral = Color(red: 0xFF / 255.0, green: 0x6B / 255.0, blue: 0x5C / 255.0)
    /// The cyan accent — the working token (live sessions, links).
    static let cyan = Color(red: 0x53 / 255.0, green: 0xC2 / 255.0, blue: 0xD8 / 255.0)

    // MARK: Spacing & typography data (`spacing` keeps the M90 name the
    // views already consume; the tokens file spells it `cardSpacing`).
    /// Vertical rhythm between dashboard cards.
    static let spacing = CGFloat(12)
    /// Card corner radius.
    static let cornerRadius = CGFloat(10)
    /// The debug-surface font size the hand-written `debugFont` uses.
    static let debugFontSize = CGFloat(11)

    // MARK: Motion (M124 T1, `docs/milestones/M124.md`): the durations,
    // curves and budgets `BraidMotion` renders. Under Reduce Motion the
    // hand-written core returns no animation at all (the M120 contract
    // — `motion.reduceMotion.policy == "none"`).
    /// status glyph/tint/badge transitions on rows and the menu bar (the M120 attention animation is this token) (150 ms, easeOut).
    static let statusChangeMs = 150
    static let statusChangeCurve = "easeOut"
    /// filter-chip and row-selection state changes in the cockpit (100 ms, easeOut).
    static let selectionMs = 100
    static let selectionCurve = "easeOut"
    /// list reorders and insertions when a background dashboard update moves rows (200 ms, easeInOut).
    static let reorderMs = 200
    static let reorderCurve = "easeInOut"
    /// non-blocking toast entrance and exit (200 ms, easeInOut).
    static let toastMs = 200
    static let toastCurve = "easeInOut"
    /// loading-skeleton opacity pulse (static under Reduce Motion) (1200 ms, easeInOut).
    static let skeletonPulseMs = 1200
    static let skeletonPulseCurve = "easeInOut"
    /// Non-blocking toasts auto-dismiss after this many milliseconds.
    static let toastDismissAfterMs = 4000
    /// M124 A1: p95 < 50 ms list navigation, < 100 ms actions; M127 A1: the cheat sheet opens in < 100 ms — the list-navigation p95 budget.
    static let listNavigationBudgetMs = 50
    /// The action p95 budget (input → paint, M124 A1).
    static let actionBudgetMs = 100
    /// The cheat-sheet open p95 budget (M127 A1).
    static let cheatSheetBudgetMs = 100

    // MARK: The M120 scripted-audit RGB twins (arithmetic over exactly
    // what renders; `AccessibilityPresentationTests` walks these).
    /// background (`#0D1628`).
    static let backgroundRGB = BraidRGB(red: 0x0D / 255.0, green: 0x16 / 255.0, blue: 0x28 / 255.0)
    /// surface (`#141F36`).
    static let surfaceRGB = BraidRGB(red: 0x14 / 255.0, green: 0x1F / 255.0, blue: 0x36 / 255.0)
    /// primaryText (`#FFFFFF`).
    static let primaryTextRGB = BraidRGB(red: 0xFF / 255.0, green: 0xFF / 255.0, blue: 0xFF / 255.0)
    /// secondaryText (`#B8B8B8`).
    static let secondaryTextRGB = BraidRGB(red: 0xB8 / 255.0, green: 0xB8 / 255.0, blue: 0xB8 / 255.0)
    /// coral (`#FF6B5C`).
    static let coralRGB = BraidRGB(red: 0xFF / 255.0, green: 0x6B / 255.0, blue: 0x5C / 255.0)
    /// cyan (`#53C2D8`).
    static let cyanRGB = BraidRGB(red: 0x53 / 255.0, green: 0xC2 / 255.0, blue: 0xD8 / 255.0)
    /// highContrastCoral (`#FF9A8B`).
    static let highContrastCoralRGB = BraidRGB(red: 0xFF / 255.0, green: 0x9A / 255.0, blue: 0x8B / 255.0)
    /// highContrastCyan (`#8CDCEB`).
    static let highContrastCyanRGB = BraidRGB(red: 0x8C / 255.0, green: 0xDC / 255.0, blue: 0xEB / 255.0)
    /// ready (`#32D74B`).
    static let readyRGB = BraidRGB(red: 0x32 / 255.0, green: 0xD7 / 255.0, blue: 0x4B / 255.0)
    /// warning (`#FF9F0A`).
    static let warningRGB = BraidRGB(red: 0xFF / 255.0, green: 0x9F / 255.0, blue: 0x0A / 255.0)
    /// neutral (`#B8B8B8`).
    static let neutralRGB = BraidRGB(red: 0xB8 / 255.0, green: 0xB8 / 255.0, blue: 0xB8 / 255.0)

    // MARK: Status glyph tables (A2: one shape + color + word per
    // status, shared by every surface).
    /// The session-status vocabulary, keyed by the wire strings.
    static let sessionGlyphs: [String: BraidStatusGlyph] = [
        "needs_attention": BraidStatusGlyph(symbol: "exclamationmark.circle", color: Self.attention, word: "needs attention"),
        "working": BraidStatusGlyph(symbol: "gearshape", color: Self.working, word: "working"),
        "completed": BraidStatusGlyph(symbol: "checkmark.circle", color: Self.ready, word: "completed"),
        "idle": BraidStatusGlyph(symbol: "moon", color: Self.neutral, word: "idle"),
        "live": BraidStatusGlyph(symbol: "bolt.fill", color: Self.working, word: "live"),
        "stale": BraidStatusGlyph(symbol: "clock.badge.exclamationmark", color: Self.warning, word: "stale"),
        "degraded": BraidStatusGlyph(symbol: "exclamationmark.triangle", color: Self.warning, word: "degraded"),
        "unknown": BraidStatusGlyph(symbol: "questionmark.circle", color: Self.neutral, word: "unknown"),
        "blind": BraidStatusGlyph(symbol: "eye.slash", color: Self.warning, word: "blind"),
        "archived": BraidStatusGlyph(symbol: "archivebox", color: Self.neutral, word: "archived"),
        "failing": BraidStatusGlyph(symbol: "xmark.octagon.fill", color: Self.attention, word: "CI failed"),
        "muted": BraidStatusGlyph(symbol: "bell.slash", color: Self.neutral, word: "muted"),
    ]

    /// The app-level menu-bar states, keyed by the `MenuBarIconState`
    /// case names (the enum lives in BraidUI, so the lookup is a string).
    static let menuBarGlyphs: [String: BraidStatusGlyph] = [
        "idle": BraidStatusGlyph(symbol: "circle.dashed", color: Self.neutral, word: nil),
        "working": BraidStatusGlyph(symbol: "bolt.fill", color: Self.working, word: nil),
        "needsAttention": BraidStatusGlyph(symbol: "exclamationmark.circle", color: Self.attention, word: nil),
        "completed": BraidStatusGlyph(symbol: "checkmark.circle", color: Self.ready, word: nil),
        "paused": BraidStatusGlyph(symbol: "pause.circle", color: Self.neutral, word: nil),
        "disconnected": BraidStatusGlyph(symbol: "bolt.slash", color: Self.neutral, word: nil),
    ]

    /// The glyph for one session status; an unrecognized status
    /// degrades to the honest unknown indicator (INV-15).
    static func sessionGlyph(for status: String) -> BraidStatusGlyph {
        sessionGlyphs[status] ?? Self.unknownGlyph
    }

    /// The glyph for one menu-bar state, by case name; an unrecognized
    /// state falls back to idle (the honest no-activity shape).
    static func menuBarGlyph(forKey state: String) -> BraidStatusGlyph {
        menuBarGlyphs[state] ?? Self.idleMenuBarGlyph
    }

    /// The honest unknown presentation (INV-15: never an empty label).
    static let unknownGlyph = BraidStatusGlyph(symbol: "questionmark.circle", color: Self.neutral, word: "unknown")
    /// The idle menu-bar fallback glyph.
    static let idleMenuBarGlyph = BraidStatusGlyph(symbol: "circle.dashed", color: Self.neutral, word: nil)
}
