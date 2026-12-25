import XCTest
@testable import BraidUI

/// M125 T1/A1 (`docs/milestones/M125.md`) — "Inventory all views × states;
/// design and implement each with illustration, text, primary action, and
/// link to docs" and A2 "No view can render an empty blank area without
/// explanation." Every honest empty state carries a remedy decision; the
/// views map it to the real view-model calls. The tables below are the
/// tested decision layer.
final class M125StateRemedyTests: XCTestCase {
    func testCockpitEmptyStatesCarryRemedies() {
        XCTAssertEqual(CockpitEmptyState.disconnected(nil).remedy, .reconnect)
        XCTAssertEqual(CockpitEmptyState.loading.remedy, .docsLinkOnly)
        XCTAssertEqual(CockpitEmptyState.noRepos.remedy, .copyReposAdd)
        XCTAssertEqual(CockpitEmptyState.noSessions.remedy, .docsLinkOnly)
        XCTAssertEqual(CockpitEmptyState.adaptersBlind.remedy, .docsLinkOnly)
        XCTAssertEqual(CockpitEmptyState.noMatches.remedy, .clearSearchAndFilters)
        XCTAssertEqual(CockpitEmptyState.populated.remedy, .docsLinkOnly)
    }

    func testSessionDetailStatesCarryRemedies() {
        XCTAssertEqual(SessionDetailEmptyState.disconnected(nil).remedy, .reconnect)
        XCTAssertEqual(SessionDetailEmptyState.unknownSession.remedy, .docsLinkOnly)
        XCTAssertEqual(SessionDetailEmptyState.populated.remedy, .docsLinkOnly)
    }

    func testPaletteStatesCarryRemedies() {
        XCTAssertEqual(PaletteEmptyState.disconnected(nil).remedy, .reconnect)
        XCTAssertEqual(PaletteEmptyState.noData.remedy, .copyReposAdd)
        XCTAssertEqual(PaletteEmptyState.noMatches.remedy, .clearSearchAndFilters)
        XCTAssertEqual(PaletteEmptyState.populated.remedy, .docsLinkOnly)
    }

    func testMenuBarIconStatesCarryRemedies() {
        XCTAssertEqual(MenuBarIconState.disconnected.remedy, .reconnect)
        for state in [MenuBarIconState.idle, .working, .needsAttention, .completed, .paused] {
            XCTAssertEqual(state.remedy, .docsLinkOnly)
        }
    }
}
