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
// and the hosted `ContextBraidPerfTests` bundle reads it back for
// `perf/last-appmetrics.json` — the report the `budgets --check-app` gate
// (M128 A1) enforces on the pinned `macos-15` runner.

import Foundation

/// The cold-start-to-usable recorder the app drives and the perf bundle
/// reads (`BraidLaunchMetrics` — M128 T1).
enum BraidLaunchMetrics {
    /// The `UserDefaults` key the launch-to-usable duration is recorded
    /// under (seconds; the report converts to the budget's milliseconds).
    static let launchToUsableKey = "braid.perf.launchToUsableSeconds"

    /// The launch anchor captured by `markLaunchStart()`; `nil` until the
    /// app's `init` runs (static storage keeps it independent of the scene
    /// lifecycle, exactly one anchor per process).
    private static var launchStart: CFAbsoluteTime?

    /// Captures the launch anchor. Called first in the app's `init` —
    /// every later call re-anchors (one process, one launch), so a
    /// re-created `App` struct never widens the window.
    static func markLaunchStart() {
        launchStart = CFAbsoluteTimeGetCurrent()
        // A new launch invalidates the previous run's record: a stale
        // value must never satisfy the hosted perf test or the budget gate.
        UserDefaults.standard.removeObject(forKey: launchToUsableKey)
    }

    /// Records the launch-to-usable duration under `launchToUsableKey`.
    /// The latest launch wins: the recorded number is always this
    /// process's own cold start, never a stale value from a previous run.
    static func markUsable() {
        guard let start = launchStart else { return }
        UserDefaults.standard.set(
            CFAbsoluteTimeGetCurrent() - start,
            forKey: launchToUsableKey
        )
    }

    /// The recorded launch-to-usable duration in seconds, or `nil` while
    /// the app has not completed its launch sequence yet (the perf suite
    /// surfaces `nil` as a missing measurement instead of a zero).
    static var recordedLaunchToUsableSeconds: Double? {
        let defaults = UserDefaults.standard
        guard defaults.object(forKey: launchToUsableKey) != nil else { return nil }
        return defaults.double(forKey: launchToUsableKey)
    }
}
