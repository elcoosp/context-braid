// `MotionTokens.swift` — the motion decision core (M124 T1,
// `docs/milestones/M124.md`).
//
// The durations and easing curves are GENERATED into `GeneratedTokens.swift`
// from `design/tokens.json` (`motion.durations`, the M123 one-tokens-file
// pipeline); this file keeps only what is genuinely behavior: the
// spec lookup, the SwiftUI `Animation` factories and the Reduce Motion
// contract. Every animated surface — the cockpit rows, the filter chips,
// the toast overlay, the menu bar — resolves through here, so a timing
// change is one tokens edit + `pnpm run design:sync`, never a view edit
// (`scripts/design/check.mjs` gate 5 rejects ad-hoc animation literals).
//
// The Reduce Motion contract is the M120 one: when the setting is on,
// nothing animates — `animation` returns `nil` and the view renders its
// end state immediately (`motion.reduceMotion.policy == "none"`).

import SwiftUI

/// One interaction's motion spec: the duration (ms) and the easing curve
/// name, exactly as the tokens file spells them. Equatable so tests pin
/// the rendered token values directly.
public struct BraidMotionSpec: Equatable, Sendable {
    /// The transition duration in milliseconds (the tokens' `ms`).
    public let ms: Int
    /// The easing curve name (the tokens' `curve`, one of the validated
    /// `easeIn` / `easeOut` / `easeInOut` / `linear` vocabulary).
    public let curve: String

    public init(ms: Int, curve: String) {
        self.ms = ms
        self.curve = curve
    }
}

/// The interactions the app animates (M124 T1). Each case maps to one
/// `motion.durations` entry in `design/tokens.json`.
public enum BraidMotionKind: String, CaseIterable, Sendable {
    /// Status glyph/tint/badge transitions on rows and the menu bar (the
    /// M120 attention animation is this token).
    case statusChange
    /// Filter-chip and row-selection state changes.
    case selection
    /// List reorders and insertions from background dashboard updates.
    case reorder
    /// Non-blocking toast entrance and exit.
    case toast
    /// The loading-skeleton opacity pulse.
    case skeletonPulse
}

/// The motion vocabulary every surface consumes (pure, testable off-AppKit).
public enum BraidMotion {
    /// The spec for one interaction, straight from the generated tokens.
    public static func spec(for kind: BraidMotionKind) -> BraidMotionSpec {
        switch kind {
        case .statusChange:
            BraidMotionSpec(ms: BraidDesign.statusChangeMs, curve: BraidDesign.statusChangeCurve)
        case .selection:
            BraidMotionSpec(ms: BraidDesign.selectionMs, curve: BraidDesign.selectionCurve)
        case .reorder:
            BraidMotionSpec(ms: BraidDesign.reorderMs, curve: BraidDesign.reorderCurve)
        case .toast:
            BraidMotionSpec(ms: BraidDesign.toastMs, curve: BraidDesign.toastCurve)
        case .skeletonPulse:
            BraidMotionSpec(ms: BraidDesign.skeletonPulseMs, curve: BraidDesign.skeletonPulseCurve)
        }
    }

    /// The SwiftUI animation for one interaction; `nil` under Reduce Motion
    /// (the M120 contract: nothing animates, the end state renders now).
    public static func animation(for kind: BraidMotionKind, reduceMotion: Bool) -> Animation? {
        guard !reduceMotion else { return nil }
        let spec = spec(for: kind)
        let seconds = Double(spec.ms) / 1000.0
        // The curve vocabulary is closed by `validateTokens`
        // (scripts/design/lib.mjs); the default is the honest ease-out
        // fallback, unreachable while the tokens file validates.
        switch spec.curve {
        case "easeIn": return .easeIn(duration: seconds)
        case "easeOut": return .easeOut(duration: seconds)
        case "easeInOut": return .easeInOut(duration: seconds)
        case "linear": return .linear(duration: seconds)
        default: return .easeOut(duration: seconds)
        }
    }

    /// The toast auto-dismiss interval in seconds (the
    /// `toastDismissAfterMs` token), for the sweeper's schedule.
    public static var toastDismissAfter: TimeInterval {
        TimeInterval(BraidDesign.toastDismissAfterMs) / 1000.0
    }

    /// The M124 A1 list-navigation budget in milliseconds
    /// ("Interaction latency p95 < 50 ms for list navigation").
    public static var listNavigationBudgetMs: Int {
        BraidDesign.listNavigationBudgetMs
    }

    /// The M124 A1 action budget in milliseconds
    /// ("< 100 ms for actions").
    public static var actionBudgetMs: Int {
        BraidDesign.actionBudgetMs
    }

    /// The M127 A1 cheat-sheet open budget in milliseconds
    /// ("Cheat sheet lists all context-relevant shortcuts and opens
    /// in < 100 ms").
    public static var cheatSheetBudgetMs: Int {
        BraidDesign.cheatSheetBudgetMs
    }
}
