// `PermissionsStateTests.swift` — the pure derivation behind the
// permissions center (M97, `docs/milestones/M97.md`). The daemon's answer
// is the truth: rows fold one-to-one, `unknown` stays a distinct state
// (INV-15), and the attention list is the honest denied/stale set.

import BraidClient
import XCTest

@testable import BraidUI

final class PermissionsStateTests: XCTestCase {
    /// One describe answer the fake stages (M97 wire shape).
    private func describe(
        axState: PermissionState = .granted,
        axStale: Bool = false,
        screenState: PermissionState = .unknown
    ) -> PermissionsDescribeResult {
        PermissionsDescribeResult(
            checked_at_ms: 5_000,
            permissions: [
                PermissionEntry(
                    deep_link:
                        "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
                    degrades: [
                        "Tab-to-repo matching falls back to browser-tab signals only — no editor-window evidence.",
                        "Window focus and cycling cannot target editor windows.",
                    ],
                    guidance_key: axStale ? "remedy.tcc.stale" : "remedy.tcc.accessibility",
                    kind: .accessibility,
                    stale: axStale,
                    state: axState,
                    why: "Window-title reads map agent tabs to repositories and drive window focus."
                ),
                PermissionEntry(
                    deep_link:
                        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
                    degrades: [
                        "Editor window titles are unavailable; matching degrades to process names only."
                    ],
                    guidance_key: "remedy.tcc.screen_capture",
                    kind: .screen_recording,
                    stale: false,
                    state: screenState,
                    why: "Window enumeration reads other apps' window names during discovery."
                ),
            ]
        )
    }

    /// The rows fold one-to-one with the wire answer, in kind order.
    func testDerivationFoldsRowsOneToOne() {
        let state = PermissionsDerivation.derive(describe())
        XCTAssertEqual(state.rows.count, 2)
        XCTAssertEqual(state.rows[0].kind, "accessibility")
        XCTAssertEqual(state.rows[0].statusTitle, "Granted")
        XCTAssertEqual(state.rows[0].guidanceKey, "remedy.tcc.accessibility")
        XCTAssertEqual(
            state.rows[0].deepLink,
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        )
        XCTAssertEqual(state.rows[0].degrades.count, 2, "A2: the reduced-mode list rides")
        XCTAssertEqual(state.checkedAtMs, 5_000, "the probe run is stamped")
    }

    /// INV-15: `unknown` is a distinct state, never folded into a guess.
    func testUnknownStaysDistinctAndNeverNeedsAttentionForStaleness() {
        let state = PermissionsDerivation.derive(describe(screenState: .unknown))
        XCTAssertEqual(state.rows[1].statusTitle, "Unknown")
        XCTAssertFalse(state.rows[1].stale)
        XCTAssertTrue(state.rows[1].needsAttention, "unknown is honest attention: verify it")
    }

    /// The attention list is the honest denied/stale set: a clean grant
    /// stays out, a denied row and a stale grant come in.
    func testAttentionListIsDeniedPlusStale() {
        let stale = PermissionsDerivation.derive(
            describe(axState: .granted, axStale: true)
        )
        XCTAssertEqual(
            stale.attentionRows.map(\.kind),
            ["accessibility"],
            "a stale grant needs attention despite being granted (T2)"
        )
        XCTAssertEqual(stale.attentionRows[0].guidanceKey, "remedy.tcc.stale")

        let denied = PermissionsDerivation.derive(describe(axState: .denied))
        XCTAssertEqual(denied.attentionRows.map(\.kind), ["accessibility"])

        let clean = PermissionsDerivation.derive(
            describe(axState: .granted, screenState: .granted)
        )
        XCTAssertTrue(clean.attentionRows.isEmpty)
    }

    /// The empty state renders nothing and stamps nothing.
    func testEmptyState() {
        XCTAssertEqual(PermissionsState.empty.rows, [])
        XCTAssertEqual(PermissionsState.empty.checkedAtMs, 0)
    }
}
