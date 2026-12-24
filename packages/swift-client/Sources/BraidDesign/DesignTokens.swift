// `DesignTokens.swift` — the design layer every front-end shares (M90 T1:
// the `BraidDesign` product ADR 0020's module layout names).
//
// M123 T2 (`docs/milestones/M123.md`): the palette, spacing, radius and
// the status glyph tables are GENERATED into `GeneratedTokens.swift` from
// `design/tokens.json` (A1: one tokens file generates Swift and TS
// constants) — this file keeps only what is genuinely hand-written: the
// namespace and its font helper, whose SwiftUI `Font` values are behavior,
// not data. Edit `design/tokens.json`, run `pnpm run design:sync`.

import SwiftUI

public enum BraidDesign {
    /// The monospaced debug typography (live dashboard JSON), sized from
    /// the generated `debugFontSize` token (default 11).
    public static func debugFont(size: CGFloat? = nil) -> Font {
        .system(size: size ?? debugFontSize, weight: .regular, design: .monospaced)
    }
}
