// `AccessibilityPresentationTests.swift` — the M120 acceptance criteria
// pinned as tests (`docs/milestones/M120.md`). Each test quotes the
// criterion it verifies:
//
// > **T2.** Non-color status indicators (shape + text), contrast ≥ 4.5:1,
// >         support Increase Contrast, Reduce Motion/Transparency.
// > **T3.** Automated checks (accessibility snapshot tests) + manual test
// >         protocol documented.
// > **A1.** Zero critical issues in an external or scripted accessibility
// >         audit.
// > **A2.** All actions reachable by keyboard; status distinguishable
// >         without color.
//
// The presentation core is pure (the `CockpitState` precedent), so every
// decision here runs off-AppKit; the contrast math is the WCAG 2.x
// relative-luminance ratio over the exact RGB the design tokens render
// with, so the scripted audit cannot drift from the shipped colors.

import BraidClient
import BraidDesign
import XCTest

@testable import BraidUI

/// Builds one main-checkout project (the `CockpitStateTests` fixture
/// shape, narrowed to the fields the M120 rows need).
private func project(_ name: String, tabs: [TabContextPayload]) -> ProjectWorkspace {
    ProjectWorkspace(
        repo_name: name,
        repo_path: "/repos/\(name)",
        tabs: tabs,
        has_alert: false,
        git_branch: "main",
        dirty_files: nil,
        favorite_editor: nil,
        last_commit_ts: nil,
        muted_until_ms: nil,
        worktree_of: nil,
        worktree_branch: nil,
        branch_ci: nil,
        pull_request: nil,
        match_details: nil
    )
}

/// Builds one browser tab session; `blind` swaps in the M37 adapter
/// health verdict the honest status rides (INV-15).
private func tab(id: Int64, status: AgentStatus, blind: Bool = false) -> TabContextPayload {
    TabContextPayload(
        browser: "chrome",
        window_id: 1,
        tab_id: id,
        url: "https://claude.ai/chat/\(id)",
        title: "Refactor the feed",
        context_snippet: "",
        status: status,
        updated_at_ms: 900,
        adapter_health: blind ? AdapterHealth(state: .blind) : nil
    )
}

/// The M120 T2 vocabulary: every status the app renders resolves to one
/// shape (SF Symbol) + one word, so meaning never rides color alone (A2).
final class AccessibilityPresentationTests: XCTestCase {
    // MARK: T2 — non-color status indicators (shape + text)

    /// A2 + T2: shape + text for every status; the words are distinct so
    /// a reader never needs the tint, and the symbols are distinct so the
    /// same holds for glances (INV-15: stale/unknown/idle never fold).
    func testEveryStatusTokenHasDistinctShapeAndWord() {
        let statuses = [
            "needs_attention", "working", "completed", "idle",
            "live", "stale", "unknown", "blind", "archived",
            "failing", "muted",
        ]
        var words: Set<String> = []
        var symbols: Set<String> = []
        for status in statuses {
            let indicator = AccessibilityPresentation.statusIndicator(status: status)
            XCTAssertFalse(indicator.word.isEmpty, "\(status) must carry a visible word")
            XCTAssertFalse(indicator.symbol.isEmpty, "\(status) must carry a shape symbol")
            words.insert(indicator.word)
            symbols.insert(indicator.symbol)
        }
        XCTAssertEqual(words.count, statuses.count, "status words must be distinct without color")
        XCTAssertEqual(symbols.count, statuses.count, "status shapes must be distinct without color")
    }

    /// The mapping is total: an unmapped status degrades to the honest
    /// unknown indicator, never an empty label (INV-15).
    func testUnknownStatusDegradesToTheHonestUnknownIndicator() {
        let indicator = AccessibilityPresentation.statusIndicator(status: "something-new")
        XCTAssertEqual(indicator.word, AccessibilityPresentation.statusIndicator(status: "unknown").word)
        XCTAssertEqual(indicator.symbol, AccessibilityPresentation.statusIndicator(status: "unknown").symbol)
    }

    /// T2 (shape + text): every session row the cockpit derivation builds
    /// carries the visible status word — the row renders the text, the
    /// tint stays redundant (the M93 derivation extended, not the view).
    func testCockpitSessionRowsCarryTheVisibleStatusWord() {
        let payload = DashboardPayload(
            projects: [
                project(name: "alpha", tabs: [tab(id: 1, status: .needsAttention)]),
                project(name: "beta", tabs: [tab(id: 2, status: .working)]),
                project(name: "gamma", tabs: [tab(id: 3, status: .idle, blind: true)]),
            ],
            sessions: nil
        )
        let state = CockpitStateDerivation.derive(
            payload: payload,
            connection: .live,
            nowMs: 1_000,
            search: "",
            filters: [],
            selection: nil,
            artifacts: []
        )
        let words = state.rows
            .filter { $0.kind == .session }
            .map(\.statusWord)
        XCTAssertTrue(words.allSatisfy { $0?.isEmpty == false }, "every session row needs a status word")
        XCTAssertTrue(words.contains("needs attention"))
        XCTAssertTrue(words.contains("working"))
        XCTAssertTrue(words.contains("blind"))
    }

    // MARK: T2 — the display adaptations

    /// Reduce Motion: the one attention transition resolves to nil — no
    /// animation is ever created under the setting (the M92 contract,
    /// moved into the core so the policy is pinned).
    func testReduceMotionKillsTheAttentionAnimation() {
        XCTAssertNil(AccessibilityPresentation.attentionAnimation(reduceMotion: true))
        XCTAssertNotNil(AccessibilityPresentation.attentionAnimation(reduceMotion: false))
    }

    /// Reduce Transparency: raised surfaces resolve to opaque fills —
    /// no material, no translucency (T2).
    func testReduceTransparencyForcesOpaqueSurfaces() {
        XCTAssertTrue(AccessibilityPresentation.surfaceOpaque(reduceTransparency: true))
        XCTAssertFalse(AccessibilityPresentation.surfaceOpaque(reduceTransparency: false))
    }

    /// Increase Contrast: the selection cue (the chip border) stays on so
    /// selected state never rides the tint alone, and the alert/accent
    /// text swaps to the raised-contrast palette variants (T2).
    func testIncreaseContrastAndNoColorSwapInCuesAndRaisedPalette() {
        XCTAssertTrue(AccessibilityPresentation.selectionCue(increaseContrast: true))
        XCTAssertTrue(AccessibilityPresentation.selectionCue(differentiateWithoutColor: true))
        XCTAssertFalse(AccessibilityPresentation.selectionCue())
        let standard = BraidDesign.alertText(increasedContrast: false)
        let raised = BraidDesign.alertText(increasedContrast: true)
        XCTAssertNotEqual(standard, raised, "Increase Contrast must change the alert text color")
        let standardAccent = BraidDesign.accentText(increasedContrast: false)
        let raisedAccent = BraidDesign.accentText(increasedContrast: true)
        XCTAssertNotEqual(standardAccent, raisedAccent, "Increase Contrast must change the accent text color")
    }

    // MARK: A1 — the scripted contrast audit

    /// A1 (scripted audit) + T2 (contrast ≥ 4.5:1): every text/background
    /// pair the app renders — in BOTH the standard and the Increase
    /// Contrast palettes — clears the WCAG AA body-text bar over the
    /// exact token RGB. The pairs list is the audit inventory the manual
    /// protocol (`docs/accessibility-audit.md`) walks too.
    func testEveryTextBackgroundPairMeetsWCAGAA() {
        let background = BraidDesign.backgroundRGB
        let surface = BraidDesign.surfaceRGB
        let pairs: [(String, BraidRGB, BraidRGB)] = [
            ("primary on background", BraidDesign.primaryTextRGB, background),
            ("primary on surface", BraidDesign.primaryTextRGB, surface),
            ("secondary on background", BraidDesign.secondaryTextRGB, background),
            ("secondary on surface", BraidDesign.secondaryTextRGB, surface),
            ("accent on background", BraidDesign.accentText(increasedContrast: false), background),
            ("accent on surface", BraidDesign.accentText(increasedContrast: false), surface),
            ("alert on background", BraidDesign.alertText(increasedContrast: false), background),
            ("alert on surface", BraidDesign.alertText(increasedContrast: false), surface),
            ("accent (increased) on background", BraidDesign.accentText(increasedContrast: true), background),
            ("accent (increased) on surface", BraidDesign.accentText(increasedContrast: true), surface),
            ("alert (increased) on background", BraidDesign.alertText(increasedContrast: true), background),
            ("alert (increased) on surface", BraidDesign.alertText(increasedContrast: true), surface),
        ]
        for (name, text, bg) in pairs {
            let ratio = BraidContrast.ratio(text, bg)
            XCTAssertGreaterThanOrEqual(
                ratio, 4.5,
                "\(name) renders at \(String(format: "%.2f", ratio)):1 — below the 4.5:1 WCAG AA bar"
            )
        }
    }
}
