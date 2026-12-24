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
    /// `SessionStatus.rawValue`, the CI/mute badge roles). Total: an
    /// unrecognized status degrades to the honest unknown indicator
    /// instead of an empty label (INV-15).
    public static func statusIndicator(status: String) -> StatusIndicator {
        switch status {
        case "needs_attention": StatusIndicator(symbol: "exclamationmark.circle", word: "needs attention")
        case "working": StatusIndicator(symbol: "gearshape", word: "working")
        case "completed": StatusIndicator(symbol: "checkmark.circle", word: "completed")
        case "idle": StatusIndicator(symbol: "moon", word: "idle")
        case "live": StatusIndicator(symbol: "bolt.fill", word: "live")
        case "stale": StatusIndicator(symbol: "clock.badge.exclamationmark", word: "stale")
        case "unknown": StatusIndicator(symbol: "questionmark.circle", word: "unknown")
        case "blind": StatusIndicator(symbol: "eye.slash", word: "blind")
        case "archived": StatusIndicator(symbol: "archivebox", word: "archived")
        case "failing": StatusIndicator(symbol: "xmark.octagon.fill", word: "CI failed")
        case "muted": StatusIndicator(symbol: "bell.slash", word: "muted")
        default: StatusIndicator(symbol: "questionmark.circle", word: "unknown")
        }
    }

    /// The one attention transition the M92 menu bar owns: nil under
    /// Reduce Motion (T2 — nothing animates when the setting asks),
    /// the settled ease-out otherwise.
    public static func attentionAnimation(reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeOut(duration: 0.15)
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
