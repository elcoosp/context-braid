// `GeneratedTokensTests.swift` — the M123 glyph-table parity audit
// (`docs/milestones/M123.md` T2/A2): the Swift test target reads
// `design/tokens.json` itself and asserts the generated
// `BraidDesign.sessionGlyphs` / `menuBarGlyphs` tables match it — the same
// drift gate `scripts/design/check.mjs` runs on Node, proven here against
// the compiled tables the native surfaces actually render. CI runs this on
// the macOS leg (`swift test`), so an edit to either side without
// re-running the generator fails the build.

import SwiftUI
import XCTest
@testable import BraidDesign
@testable import BraidUI

/// The subset of `design/tokens.json` the parity pins read (Decodable
/// ignores the schema's other keys).
private struct TokensDoc: Decodable {
    let color: ColorBlock
    let status: StatusBlock

    struct ColorBlock: Decodable {
        let semantic: [String: Variants]
    }

    struct StatusBlock: Decodable {
        let session: [String: Glyph]
        let menuBar: [String: Glyph]
    }

    struct Glyph: Decodable {
        let sfSymbol: String
        let color: String
        let word: String?
    }

    struct Variants: Decodable {
        let dark: String
        let highContrastDark: String
    }
}

final class GeneratedTokensTests: XCTestCase {
    /// The tokens document, read from the repo root (`design/tokens.json`).
    private func tokens() throws -> TokensDoc {
        try JSONDecoder().decode(
            TokensDoc.self,
            from: Data(contentsOf: Self.tokensURL())
        )
    }

    /// `#filePath` = …/packages/swift-client/Tests/BraidUITests/ — five
    /// `deletingLastPathComponent` calls land on the repo root.
    private static func tokensURL() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("design/tokens.json")
    }

    /// `#RRGGBB` → 0…1 components, the form `BraidRGB` carries.
    private func components(_ hex: String) -> (Double, Double, Double) {
        let n = hex.dropFirst()
        func channel(_ i: Int) -> Double {
            Double(Int(String(n.dropFirst(i).prefix(2)), radix: 16) ?? 0) / 255.0
        }
        return (channel(0), channel(2), channel(4))
    }

    /// A2: the generated session table is exactly the tokens vocabulary,
    /// with the M120 shape+word pairs byte-identical.
    func testSessionGlyphsMatchTheTokensFile() throws {
        let doc = try tokens()
        XCTAssertEqual(
            Set(BraidDesign.sessionGlyphs.keys),
            Set(doc.status.session.keys),
            "the generated session table and tokens.json disagree on the vocabulary"
        )
        for (key, fixture) in doc.status.session {
            let glyph = try XCTUnwrap(BraidDesign.sessionGlyphs[key], "missing \(key)")
            XCTAssertEqual(glyph.symbol, fixture.sfSymbol, "\(key): shape drift")
            XCTAssertEqual(glyph.word, fixture.word, "\(key): word drift")
        }
    }

    /// A2: the menu-bar table covers the app states and carries no words.
    func testMenuBarGlyphsMatchTheTokensFile() throws {
        let doc = try tokens()
        XCTAssertEqual(
            Set(BraidDesign.menuBarGlyphs.keys),
            Set(doc.status.menuBar.keys),
            "the generated menu-bar table and tokens.json disagree"
        )
        for (key, fixture) in doc.status.menuBar {
            let glyph = try XCTUnwrap(BraidDesign.menuBarGlyphs[key], "missing \(key)")
            XCTAssertEqual(glyph.symbol, fixture.sfSymbol, "\(key): shape drift")
            XCTAssertNil(glyph.word, "\(key): menu-bar states carry no word")
        }
    }

    /// A2: every `MenuBarIconState` case renders — the enum's raw value is
    /// the table key, so no case may fall back to idle silently.
    func testEveryMenuBarIconStateResolvesFromTheTable() throws {
        let doc = try tokens()
        for state in MenuBarIconState.allCases {
            XCTAssertNotNil(
                doc.status.menuBar[state.rawValue],
                "MenuBarIconState.\(state.rawValue) has no token entry"
            )
            XCTAssertEqual(
                state.symbolName,
                BraidDesign.menuBarGlyph(forKey: state.rawValue).symbol
            )
        }
    }

    /// INV-15: an unrecognized status degrades to the honest unknown
    /// indicator, never an empty shape or word.
    func testUnknownStatusDegradesToTheHonestIndicator() {
        let glyph = BraidDesign.sessionGlyph(for: "definitely-not-a-status")
        XCTAssertEqual(glyph.symbol, "questionmark.circle")
        XCTAssertEqual(glyph.word, "unknown")
        XCTAssertEqual(glyph, BraidDesign.sessionGlyph(for: "unknown"))
    }

    /// The M120 audit walks the generated RGB twins, so the twins must be
    /// the exact hexes the tokens file pins (the scripted half of the
    /// contrast audit consumes these constants — see
    /// `AccessibilityPresentationTests`).
    func testAuditTwinsMatchTheTokenHexes() throws {
        let doc = try tokens()
        let pairs: [(String, BraidRGB, String)] = [
            ("coral", BraidDesign.coralRGB, doc.color.semantic["attention"]?.dark ?? ""),
            ("cyan", BraidDesign.cyanRGB, doc.color.semantic["working"]?.dark ?? ""),
            (
                "highContrastCoral",
                BraidDesign.highContrastCoralRGB,
                doc.color.semantic["attention"]?.highContrastDark ?? ""
            ),
            (
                "highContrastCyan",
                BraidDesign.highContrastCyanRGB,
                doc.color.semantic["working"]?.highContrastDark ?? ""
            ),
        ]
        for (name, twin, hex) in pairs {
            let (r, g, b) = components(hex)
            XCTAssertEqual(twin.red, r, accuracy: 0.0001, "\(name): red drift")
            XCTAssertEqual(twin.green, g, accuracy: 0.0001, "\(name): green drift")
            XCTAssertEqual(twin.blue, b, accuracy: 0.0001, "\(name): blue drift")
        }
    }
}
