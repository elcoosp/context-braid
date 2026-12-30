// `AccessibilityPresentation.swift` — the accessibility decision core
// (M120 T2, `docs/milestones/M120.md`): every presentation decision the
// display settings own, derived once, off-AppKit, so the views stay 1:1
// projections (the `CockpitState` precedent, ADR 0020 §4).
//
// Three contracts live here:
// - The status vocabulary: every status the app can render resolves to
//   one shape (an SF Symbol name) plus one word — meaning never rides
//   color alone (T2, A2). The words are distinct across the vocabulary,
//   so INV-15's honest states (live/stale/unknown/blind) stay separate
//   for a reader who cannot use the tint.
// - The display adaptations: Reduce Motion kills the one attention
//   animation, Reduce Transparency forces opaque surfaces, Increase
//   Contrast / Differentiate Without Color turn the non-color selection
//   cues on (T2). The views read the `@Environment` values and call
//   these pure functions; the settings never touch state derivation.
// - The contrast palette swap rides `BraidDesign` (the token layer, M120
//   T2); this core stays color-free on purpose.

import BraidDesign
import SwiftUI

/// One status's non-color presentation: the shape and the word the row,
/// widget or menu renders so the state is readable without the tint
/// (M120 T2: "Non-color status indicators (shape + text)").
public struct StatusIndicator: Equatable, Sendable {
    /// The SF Symbol name carrying the shape half of the contract.
    public let symbol: String
    /// The short visible word carrying the text half ("needs attention",
    /// "stale", "blind", …) — stable English per the M92 i18n deviation
    /// precedent for the Swift state cores.
    public let word: String

    public init(symbol: String, word: String) {
        self.symbol = symbol
        self.word = word
    }
}

/// The M120 presentation decisions (pure, testable off-AppKit).
public enum AccessibilityPresentation {
    /// The status vocabulary, keyed by the raw status strings the wire
    /// and the state cores already render (`TabStatus.rawValue`,
    /// `SessionStatus.rawValue`, the CI/mute badge roles). M123 T2: the
    /// shape + word pairs are GENERATED (`BraidDesign.sessionGlyphs`,
    /// `design/tokens.json`) — the same table Raycast, the widgets and
    /// the menu bar consume (A2); this wrapper keeps the M120
    /// shape+word-only contract. Total: an unrecognized status degrades
    /// to the honest unknown indicator instead of an empty label
    /// (INV-15).
    public static func statusIndicator(status: String) -> StatusIndicator {
        let glyph = BraidDesign.sessionGlyph(for: status)
        return StatusIndicator(symbol: glyph.symbol, word: glyph.word ?? "unknown")
    }

    /// The one attention transition the M92 menu bar owns: nil under
    /// Reduce Motion (T2 — nothing animates when the setting asks), the
    /// token `statusChange` transition otherwise. M124 T1: the M120
    /// hand-timed 150 ms ease-out became the `statusChange` motion token
    /// (`design/tokens.json`), and every surface — this helper included —
    /// resolves through `BraidMotion` (the `scripts/design/check.mjs`
    /// motion gate rejects ad-hoc animation literals).
    public static func attentionAnimation(reduceMotion: Bool) -> Animation? {
        BraidMotion.animation(for: .statusChange, reduceMotion: reduceMotion)
    }

    /// Reduce Transparency: raised surfaces render opaque — true means
    /// "use the opaque fill, never a material" (T2).
    public static func surfaceOpaque(reduceTransparency: Bool) -> Bool {
        reduceTransparency
    }

    /// Increase Contrast / Differentiate Without Color: the non-color
    /// selection cue (the chip border, the shape prefix) switches on so
    /// selected state never rides the tint alone (T2).
    public static func selectionCue(
        increaseContrast: Bool = false,
        differentiateWithoutColor: Bool = false
    ) -> Bool {
        increaseContrast || differentiateWithoutColor
    }
}
