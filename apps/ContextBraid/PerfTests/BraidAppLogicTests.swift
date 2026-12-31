// `BraidAppLogicTests.swift` — hosted logic coverage for the app's launch
// lifecycle and menu-bar badge rules (M92/M117/M128).
//
// These run in the real app process alongside `BraidAppPerfTests`, so they
// pin the rules the menu-bar and launch-metrics paths depend on without
// adding another host target. They use an isolated `BraidLaunchMetrics.Recorder`
// so they never touch the app's real launch record read by the perf suite.

import XCTest
@testable import ContextBraid

@MainActor
final class BraidAppLogicTests: XCTestCase {
    /// M117 T1: the attention inbox wins while it has pending items; an empty
    /// inbox falls back to the dashboard attention count, and a large inbox
    /// clamps to `Int.max` rather than trapping.
    func testMenuBarBadgePrefersInboxAndFallsBackToDashboard() {
        XCTAssertEqual(ContextBraidApp.menuBarBadge(dashboard: 4, inbox: 0), 4)
        XCTAssertEqual(ContextBraidApp.menuBarBadge(dashboard: 4, inbox: 3), 3)
        XCTAssertEqual(ContextBraidApp.menuBarBadge(dashboard: 0, inbox: 0), 0)
        XCTAssertEqual(ContextBraidApp.menuBarBadge(dashboard: 4, inbox: UInt64.max), Int.max)
    }

    /// M128 T1: `markUsable` records the elapsed window between the launch
    /// anchor and the usable marker.
    func testMarkUsableRecordsTheWindowFromTheLaunchAnchor() throws {
        let clock = TestClock()
        let (recorder, defaults, suite) = makeRecorder(clock: clock)
        defer { defaults.removePersistentDomain(forName: suite) }
        recorder.markLaunchStart()
        clock.now = 100.25
        recorder.markUsable()
        let seconds = try XCTUnwrap(recorder.recordedLaunchToUsableSeconds)
        XCTAssertEqual(seconds, 0.25, accuracy: 0.000_001)
    }

    /// M128 T1: a new launch clears the previous run's record before the
    /// current launch completes, so a stale value can never satisfy the
    /// budget gate.
    func testMarkLaunchStartClearsThePreviousRecord() {
        let clock = TestClock()
        let (recorder, defaults, suite) = makeRecorder(clock: clock)
        defer { defaults.removePersistentDomain(forName: suite) }
        recorder.markLaunchStart()
        clock.now = 100.25
        recorder.markUsable()
        XCTAssertNotNil(recorder.recordedLaunchToUsableSeconds)
        recorder.markLaunchStart()
        XCTAssertNil(
            recorder.recordedLaunchToUsableSeconds,
            "a fresh launch anchor must invalidate the previous launch record"
        )
    }

    private func makeRecorder(
        clock: TestClock
    ) -> (BraidLaunchMetrics.Recorder, UserDefaults, String) {
        let suite = "BraidAppLogicTests.\(UUID().uuidString)"
        guard let defaults = UserDefaults(suiteName: suite) else {
            fatalError("could not create an isolated UserDefaults suite")
        }
        let recorder = BraidLaunchMetrics.Recorder(
            defaults: defaults,
            now: { clock.now }
        )
        return (recorder, defaults, suite)
    }
}

private final class TestClock {
    var now = 100.0
}
