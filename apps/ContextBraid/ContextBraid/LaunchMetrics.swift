// `LaunchMetrics.swift` — the app's own cold-start-to-usable recorder
// (M128 T1, `docs/milestones/M128.md`: "Instruments/XCTest metrics for
// launch, memory, CPU, energy; CI gates against budgets").
//
// The menu bar utility must be nearly free when idle (INV-16), and the
// plan's app budget is "cold start to usable < 500 ms" (ROADMAP §6). The
// honest measurement of that window is the app's own: `markLaunchStart()`
// runs first in the app's `init` (the earliest app-controlled code —
// process start → main → `App.init` is the unmeasured dyld/SwiftUI delta,
// documented as the report's basis), and `markUsable()` runs when the
// launch-time surfaces are live — the menu bar startup task that starts
// the M92 session, registers the M98 hotkeys and starts the M100/M118
// launch surfaces.
//
// XCUIApplication launch automation would need an Accessibility TCC grant
// the pinned CI runners do not carry, so the app records its own window
// and `scripts/measure-app-metrics.sh` reads it back from a standalone
// app launch for `perf/last-appmetrics.json` — the report the
// `budgets --check-app` gate (M128 A1) enforces on the pinned `macos-15`
// runner.

import Foundation

/// The cold-start-to-usable recorder the app drives and the perf bundle
/// reads (`BraidLaunchMetrics` — M128 T1).
enum BraidLaunchMetrics {
    /// The `UserDefaults` key the launch-to-usable duration is recorded
    /// under (seconds; the report converts to the budget's milliseconds).
    static let launchToUsableKey = "braid.perf.launchToUsableSeconds"

    /// One launch's anchor and record. Injectable defaults and clock keep
    /// logic tests off the app's real `UserDefaults.standard` record — the
    /// perf suite must only ever read the real app launch.
    final class Recorder {
        private let defaults: UserDefaults
        private let key: String
        private let now: () -> Double
        private var launchStart: Double?

        init(
            defaults: UserDefaults = .standard,
            key: String = BraidLaunchMetrics.launchToUsableKey,
            now: @escaping () -> Double = { CFAbsoluteTimeGetCurrent() }
        ) {
            self.defaults = defaults
            self.key = key
            self.now = now
        }

        /// Captures the launch anchor and invalidates any previous record:
        /// a stale value must never satisfy the hosted perf test or the
        /// budget gate.
        func markLaunchStart() {
            launchStart = now()
            defaults.removeObject(forKey: key)
        }

        /// Records the launch-to-usable duration. The latest launch wins:
        /// the recorded number is always this process's own cold start,
        /// never a stale value from a previous run.
        func markUsable() {
            guard let start = launchStart else { return }
            defaults.set(now() - start, forKey: key)
        }

        /// The recorded launch-to-usable duration in seconds, or `nil` while
        /// the app has not completed its launch sequence yet (the perf suite
        /// surfaces `nil` as a missing measurement instead of a zero).
        var recordedLaunchToUsableSeconds: Double? {
            guard defaults.object(forKey: key) != nil else { return nil }
            return defaults.double(forKey: key)
        }
    }

    private static let appRecorder = Recorder()

    /// Captures the launch anchor. Called first in the app's `init` —
    /// every later call re-anchors (one process, one launch), so a
    /// re-created `App` struct never widens the window.
    static func markLaunchStart() {
        appRecorder.markLaunchStart()
    }

    /// Records the launch-to-usable duration under `launchToUsableKey`.
    static func markUsable() {
        appRecorder.markUsable()
    }

    /// The recorded launch-to-usable duration in seconds, or `nil` while
    /// the app has not completed its launch sequence yet.
    static var recordedLaunchToUsableSeconds: Double? {
        appRecorder.recordedLaunchToUsableSeconds
    }
}
