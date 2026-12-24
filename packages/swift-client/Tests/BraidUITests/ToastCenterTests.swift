// `ToastCenterTests.swift` — the non-blocking toast queue (M124 T1,
// `docs/milestones/M124.md`). The decision core runs on the main actor
// with an injected clock, so every dismissal here is scripted — no
// sleeps (M24's fake rule).

import XCTest

@testable import BraidUI

@MainActor
final class ToastCenterTests: XCTestCase {
    /// A stepped epoch-ms clock the tests advance by hand.
    private final class Clock: @unchecked Sendable {
        var now: UInt64 = 1_000
        func tick(_ ms: UInt64) { now += ms }
    }

    func testPostLeadsWithTheNewestToast() {
        let clock = Clock()
        let center = ToastCenter(dismissAfterMs: 4_000) { clock.now }
        center.post(kind: .confirmed, title: "first")
        clock.tick(10)
        center.post(kind: .failed, title: "second")
        XCTAssertEqual(center.toasts.map(\.title), ["second", "first"])
    }

    func testSweepDropsOnlyExpiredToasts() {
        let clock = Clock()
        let center = ToastCenter(dismissAfterMs: 4_000) { clock.now }
        center.post(kind: .confirmed, title: "done")
        clock.tick(3_999)
        center.sweep()
        XCTAssertEqual(center.toasts.count, 1, "a toast inside its window stays")
        clock.tick(1)
        center.sweep()
        XCTAssertTrue(center.toasts.isEmpty, "the token deadline dismisses")
    }

    func testCapacityDropsTheOldest() {
        let clock = Clock()
        let center = ToastCenter(dismissAfterMs: 60_000) { clock.now }
        for index in 0..<5 {
            center.post(kind: .confirmed, title: "toast \(index)")
            clock.tick(1)
        }
        XCTAssertEqual(center.toasts.count, ToastCenter.capacity)
        XCTAssertEqual(
            center.toasts.map(\.title),
            ["toast 4", "toast 3", "toast 2"],
            "the queue holds the three newest"
        )
    }

    func testDismissRemovesOneToastImmediately() throws {
        let clock = Clock()
        let center = ToastCenter(dismissAfterMs: 60_000) { clock.now }
        center.post(kind: .confirmed, title: "stays")
        center.post(kind: .notice, title: "doomed")
        let doomed = try XCTUnwrap(center.toasts.first { $0.title == "doomed" })
        center.dismiss(doomed.id)
        XCTAssertEqual(center.toasts.map(\.title), ["stays"])
    }

    /// M120's word contract: the outcome never rides the tint alone, so
    /// the words must stay distinct across the vocabulary.
    func testOutcomeWordsAreDistinct() {
        let words: Set<String> = [
            CockpitToastKind.confirmed.word,
            CockpitToastKind.notice.word,
            CockpitToastKind.rolledBack.word,
            CockpitToastKind.failed.word,
        ]
        XCTAssertEqual(words.count, 4)
        XCTAssertEqual(CockpitToastKind.rolledBack.word, "rolled back")
    }

    func testToastCarriesKindTitleAndDetail() {
        let clock = Clock()
        let center = ToastCenter(dismissAfterMs: 4_000) { clock.now }
        center.post(
            kind: .rolledBack, title: "Mute rolled back",
            detail: "the daemon refused it"
        )
        let toast = center.toasts[0]
        XCTAssertEqual(toast.kind, .rolledBack)
        XCTAssertEqual(toast.detail, "the daemon refused it")
        XCTAssertEqual(toast.createdAtMs, 1_000)
    }
}
