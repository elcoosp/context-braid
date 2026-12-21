// `DesignTokens.swift` — the design layer every front-end shares (M90 T1:
// the `BraidDesign` product ADR 0020's module layout names).
//
// M123 owns the full visual design system; this scaffold ships the tokens
// the debug surface (M90 A1) already needs so later milestones extend one
// file instead of inventing ad-hoc colors.

import SwiftUI

/// The shared color ramp (the deep obsidian-navy visual language of
/// `docs/releases/`, `#0D1628`, with the coral-to-cyan highlights).
public enum BraidDesign {
    /// The app background (obsidian navy).
    public static let background = Color(red: 0x0D / 255.0, green: 0x16 / 255.0, blue: 0x28 / 255.0)

    /// Raised surfaces on the background.
    public static let surface = Color(red: 0x14 / 255.0, green: 0x1F / 255.0, blue: 0x36 / 255.0)

    /// The coral accent (alerts, needs-attention).
    public static let coral = Color(red: 0xFF / 255.0, green: 0x6B / 255.0, blue: 0x5C / 255.0)

    /// The cyan accent (live sessions, links).
    public static let cyan = Color(red: 0x53 / 255.0, green: 0xC2 / 255.0, blue: 0xD8 / 255.0)

    /// Muted secondary text.
    public static let secondaryText = Color(white: 0.72)

    /// Vertical rhythm between dashboard cards.
    public static let spacing: CGFloat = 12

    /// Card corner radius.
    public static let cornerRadius: CGFloat = 10

    /// The monospaced debug typography (live dashboard JSON).
    public static func debugFont(size: CGFloat = 11) -> Font {
        .system(size: size, weight: .regular, design: .monospaced)
    }
}
