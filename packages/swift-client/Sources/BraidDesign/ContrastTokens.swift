// `ContrastTokens.swift` — the M120 scripted-contrast layer of the design
// system (`docs/milestones/M120.md` T2/A1): the WCAG 2.x relative-
// luminance ratio over the exact RGB the design tokens render with, the
// token twins every audit pair reads, and the Increase Contrast palette
// variants the views swap in when the system setting is on.
//
// The math is Foundation-only so the audit test cannot drift from the
// shipped colors: the palette RGB below is written next to the `Color`
// twins in `DesignTokens.swift` from the same hex constants, and
// `AccessibilityPresentationTests` walks every text/background pair over
// both palettes (the scripted half of the audit; the manual half lives
// in `docs/accessibility-audit.md`).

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
    // The token twins: the same hex constants `DesignTokens.swift` turns
    // into `Color` values, kept as arithmetic RGB so the audit computes
    // over exactly what renders. Keep the two lists in sync — the audit
    // test pins the pairs both palettes must clear.

    /// The app background (obsidian navy `#0D1628`).
    static let backgroundRGB = BraidRGB(red: 0x0D / 255.0, green: 0x16 / 255.0, blue: 0x28 / 255.0)

    /// Raised surfaces (`#141F36`).
    static let surfaceRGB = BraidRGB(red: 0x14 / 255.0, green: 0x1F / 255.0, blue: 0x36 / 255.0)

    /// Primary text (white).
    static let primaryTextRGB = BraidRGB(red: 1, green: 1, blue: 1)

    /// Muted secondary text (72 % white).
    static let secondaryTextRGB = BraidRGB(red: 0.72, green: 0.72, blue: 0.72)

    /// The coral accent as arithmetic RGB (`#FF6B5C`).
    static let coralRGB = BraidRGB(red: 0xFF / 255.0, green: 0x6B / 255.0, blue: 0x5C / 255.0)

    /// The cyan accent as arithmetic RGB (`#53C2D8`).
    static let cyanRGB = BraidRGB(red: 0x53 / 255.0, green: 0xC2 / 255.0, blue: 0xD8 / 255.0)

    /// The Increase Contrast coral (`#FF9A8B`): the alert text keeps its
    /// hue while clearing the same 4.5:1 bar with more headroom.
    static let highContrastCoralRGB = BraidRGB(red: 0xFF / 255.0, green: 0x9A / 255.0, blue: 0x8B / 255.0)

    /// The Increase Contrast cyan (`#8CDCEB`).
    static let highContrastCyanRGB = BraidRGB(red: 0x8C / 255.0, green: 0xDC / 255.0, blue: 0xEB / 255.0)

    /// The alert text color for one display state: the Increase Contrast
    /// variant when the setting is on (M120 T2), the standard coral
    /// otherwise. Every alert tint and error text in the app resolves
    /// through this so the setting can never be half-applied.
    static func alertColor(increasedContrast: Bool) -> Color {
        increasedContrast ? highContrastCoral : coral
    }

    /// The accent text color for one display state (links, live markers,
    /// the cheat-sheet keys) under the same rule.
    static func accentColor(increasedContrast: Bool) -> Color {
        increasedContrast ? highContrastCyan : cyan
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
