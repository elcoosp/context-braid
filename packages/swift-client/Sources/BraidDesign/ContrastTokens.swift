// `ContrastTokens.swift` — the M120 scripted-contrast layer of the design
// system (`docs/milestones/M120.md` T2/A1): the WCAG 2.x relative-
// luminance ratio over the exact RGB the design tokens render with, and
// the Increase Contrast resolvers the views consult when the system
// setting is on.
//
// M123 (`docs/milestones/M123.md`): the palette constants themselves are
// GENERATED into `GeneratedTokens.swift` from `design/tokens.json` — the
// old hand-mirrored "keep the two lists in sync" warning is gone because
// the `Color` values and their arithmetic RGB twins now come from one
// file. This layer keeps the math (Foundation-only, so the audit cannot
// drift from what renders) and the resolvers; the
// `AccessibilityPresentationTests` audit walks the generated twins.

import SwiftUI

/// One sRGB color as 0…1 components — the arithmetic form the contrast
/// math consumes (the `Color` values carry no readable components).
public struct BraidRGB: Equatable, Sendable {
    public let red: Double
    public let green: Double
    public let blue: Double

    public init(red: Double, green: Double, blue: Double) {
        self.red = red
        self.green = green
        self.blue = blue
    }
}

/// The WCAG 2.x contrast machinery (the M120 A1 scripted audit's engine).
public enum BraidContrast {
    /// The sRGB relative luminance (WCAG 2.x): linearize each channel,
    /// then the 0.2126/0.7152/0.0722 weighting.
    public static func relativeLuminance(_ color: BraidRGB) -> Double {
        func linearize(_ channel: Double) -> Double {
            channel <= 0.039_28 ? channel / 12.92 : pow((channel + 0.055) / 1.055, 2.4)
        }
        let red = linearize(color.red)
        let green = linearize(color.green)
        let blue = linearize(color.blue)
        return 0.212_6 * red + 0.715_2 * green + 0.072_2 * blue
    }

    /// The contrast ratio (WCAG 2.x): the lighter luminance plus 0.05
    /// over the darker plus 0.05, on the 1…21 scale.
    public static func ratio(_ first: BraidRGB, _ second: BraidRGB) -> Double {
        let lighter = max(relativeLuminance(first), relativeLuminance(second))
        let darker = min(relativeLuminance(first), relativeLuminance(second))
        return (lighter + 0.05) / (darker + 0.05)
    }
}

public extension BraidDesign {
    /// The alert text color for one display state: the Increase Contrast
    /// variant when the setting is on (M120 T2), the standard coral
    /// otherwise. Every alert tint and error text in the app resolves
    /// through this so the setting can never be half-applied.
    static func alertColor(increasedContrast: Bool) -> Color {
        increasedContrast ? highContrastAttention : attention
    }

    /// The accent text color for one display state (links, live markers,
    /// the cheat-sheet keys) under the same rule.
    static func accentColor(increasedContrast: Bool) -> Color {
        increasedContrast ? highContrastWorking : working
    }

    /// The arithmetic twins of `alertColor` the audit walks.
    static func alertText(increasedContrast: Bool) -> BraidRGB {
        increasedContrast ? highContrastCoralRGB : coralRGB
    }

    /// The arithmetic twins of `accentColor` the audit walks.
    static func accentText(increasedContrast: Bool) -> BraidRGB {
        increasedContrast ? highContrastCyanRGB : cyanRGB
    }
}
