// `BraidAppPerfTests.swift` — the app's XCTest metrics bundle (M128 T1,
// `docs/milestones/M128.md`: "Instruments/XCTest metrics for launch,
// memory, CPU, energy; CI gates against budgets").
//
// Hosted unit tests: the bundle loads into the real app process
// (`TEST_HOST` = ContextBraid.app), so every measurement below is of the
// app itself — no simulation, no second process. Three layers, all real:
//
// 1. XCTest metric classes (`XCTMemoryMetric`, `XCTCPUMetric`,
//    `XCTClockMetric`) run the plan's `measure(metrics:)` passes over a
//    real launch-path workload (menu bar view model construction — the
//    M92 pipeline the app builds at launch) and record the official runs
//    into the xcresult.
// 2. The process-level capture reads the app's real resident memory and
//    CPU time via `proc_pidinfo(PROC_PIDTASKINFO)` for the budget report;
//    XCTest does not expose measured values programmatically, so the
//    report carries the directly sampled numbers. The cold-launch window
//    is the app's own `BraidLaunchMetrics` record (the plan's "cold start
//    to usable"), read back from `UserDefaults` in-process.
// 3. The report writer emits `perf/last-appmetrics.json` when
//    `BRAID_APPMETRICS_OUT` is set (the CI `app-budgets` job sets it);
//    the `budgets --check-app` gate (M128 A1) enforces
//    `perf/budgets.toml` against that file on the pinned `macos-15`
//    runner. Sanity assertions here are deliberately loose — the budget
//    numbers have exactly one source of truth, the budgets file.
//
// Out of scope on hosted runners, by design (documented in
// `perf/budgets.toml`): XCUIApplication launch/popover automation needs an
// Accessibility TCC grant hosted runners do not carry, so the popover row
// stays recorded-not-enforced, and energy stays the M128 T3 Instruments
// audit (A2) — `XCTEnergyMetric` is an iOS metric, not a macOS CI number.

import BraidClient
import BraidUI
import Darwin
import XCTest
@testable import ContextBraid

/// Accumulates the report's metrics across the suite and rewrites the
/// report file after every contributing test (XCTest runs the class's
/// methods serially, so the last write carries all of them).
private final class AppMetricsReport {
    /// The report shape the `budgets --check-app` gate parses
    /// (`xtask/src/budgets.rs` `Metrics`): the runner class plus one
    /// measured metric per budget row.
    private(set) var metrics: [String: Double] = [:]
    private let lock = NSLock()

    /// Extra report fields documenting the measurement basis (the gate
    /// ignores unknown keys; the report stays honest about what it is).
    private static let basis = [
        "app_cold_launch_ms: BraidLaunchMetrics (App.init → menu-bar startup task complete);",
        "app_rss_mb / app_idle_cpu_percent: proc_pidinfo(PROC_PIDTASKINFO) samples of the app process;",
        "XCTest metrics (XCTMemoryMetric/XCTCPUMetric/XCTClockMetric) recorded into the xcresult",
    ].joined(separator: " ")
    private static let measuredBy = "ContextBraidPerfTests (hosted in ContextBraid.app, M128 T1)"
    private static let recordedFor = "M128 A1 (docs/milestones/M128.md): app budget gate report"

    /// Adds metrics and rewrites `BRAID_APPMETRICS_OUT` when set.
    func record(_ additions: [String: Double]) {
        lock.lock()
        defer { lock.unlock() }
        for (key, value) in additions {
            metrics[key] = value
        }
        guard let out = ProcessInfo.processInfo.environment["BRAID_APPMETRICS_OUT"],
              !out.isEmpty
        else { return }
        let runner: String = {
            #if arch(arm64)
                let arch = "arm64"
            #elseif arch(x86_64)
                let arch = "x86_64"
            #else
                let arch = "unknown"
            #endif
            return "macos-\(arch)-github-hosted"
        }()
        let report: [String: Any] = [
            "runner": runner,
            "metrics": metrics,
            "recorded_for": Self.recordedFor,
            "basis": Self.basis,
            "measured_by": Self.measuredBy,
        ]
        do {
            let data = try JSONSerialization.data(
                withJSONObject: report,
                options: [.prettyPrinted, .sortedKeys]
            )
            try data.write(to: URL(fileURLWithPath: out), options: .atomic)
        } catch {
            // A report the gate cannot read must fail the gate, not the
            // test run — the gate surfaces the missing/broken file itself.
            NSLog("BraidAppPerfTests: failed to write %@: %@", out, String(describing: error))
        }
    }

    /// The shared collector (one report per test run).
    static let shared = AppMetricsReport()
}

/// The real process capture: resident memory and cumulative CPU time of
/// the app process (the host this bundle runs in).
private func sampleTaskInfo() -> (residentBytes: UInt64, cpuSeconds: Double)? {
    var info = proc_taskinfo()
    let size = Int32(MemoryLayout<proc_taskinfo>.size)
    let result = proc_pidinfo(getpid(), PROC_PIDTASKINFO, 0, &info, size)
    guard result == size else { return nil }
    // `pti_total_user`/`pti_total_system` are microsecond totals.
    let cpuSeconds = Double(info.pti_total_user) / 1_000_000
        + Double(info.pti_total_system) / 1_000_000
    return (info.pti_resident_size, cpuSeconds)
}

/// The app's own budget evidence, sampled from inside the app process
/// (M128 T1). Method bodies keep the budget numbers out: enforcement is
/// the `budgets --check-app` gate against `perf/budgets.toml` (A1), so a
/// slow CI box fails the gate, never a duplicated constant here.
@MainActor
final class BraidAppPerfTests: XCTestCase {
    /// The plan's cold-start budget, read back from the app's own launch
    /// record: "cold start to usable (app) < 500 ms" (ROADMAP §6, M128
    /// T1). Sanity-bounded only; the gate enforces the real number.
    func testColdLaunchWindowIsRecordedForTheBudgetGate() throws {
        // The hosted app's MenuBarExtra startup task marks usable
        // asynchronously after the test bundle begins; wait for that
        // marker instead of racing app launch.
        let deadline = Date().addingTimeInterval(15)
        while BraidLaunchMetrics.recordedLaunchToUsableSeconds == nil && Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        let seconds = try XCTUnwrap(
            BraidLaunchMetrics.recordedLaunchToUsableSeconds,
            "the app did not record its launch-to-usable window — the menu bar startup task never completed (M128 T1 basis)"
        )
        XCTAssertGreaterThan(seconds, 0, "a launch window is a positive duration")
        let ms = seconds * 1_000
        AppMetricsReport.shared.record(["app_cold_launch_ms": ms])
        XCTAssertLessThan(
            ms, 60_000,
            "sanity ceiling only — the 500 ms budget is the gate's (M128 A1)"
        )
    }

    /// The plan's resident-memory budget: "App RSS / idle CPU < 80 MB /
    /// < 0.3 %" (ROADMAP §6, M128 T1). Samples the app's real RSS via
    /// `proc_pidinfo(PROC_PIDTASKINFO)`.
    func testResidentMemoryIsSampledForTheBudgetGate() throws {
        let info = try XCTUnwrap(
            sampleTaskInfo(),
            "proc_pidinfo(PROC_PIDTASKINFO) must describe the app process"
        )
        let mb = Double(info.residentBytes) / (1_024 * 1_024)
        XCTAssertGreaterThan(mb, 0, "a live process has a positive footprint")
        AppMetricsReport.shared.record(["app_rss_mb": mb])
    }

    /// The plan's idle-CPU budget (M128 T1): the app's CPU-time delta over
    /// a five-second idle window (the metric is defined over an idle
    /// window; a shorter one is noise-dominated). The main thread sleeps,
    /// so the sample is the app's genuine idle behavior.
    func testIdleCpuIsSampledForTheBudgetGate() throws {
        let start = try XCTUnwrap(sampleTaskInfo(), "baseline CPU sample")
        Thread.sleep(forTimeInterval: 5)
        let end = try XCTUnwrap(sampleTaskInfo(), "closing CPU sample")
        let cpuDelta = max(0, end.cpuSeconds - start.cpuSeconds)
        let percent = cpuDelta / 5.0 * 100.0
        AppMetricsReport.shared.record(["app_idle_cpu_percent": percent])
    }

    /// The plan's "XCTest metrics" pass (M128 T1): `measure(metrics:)` with
    /// `XCTMemoryMetric`/`XCTCPUMetric`/`XCTClockMetric` over a real
    /// launch-path workload — the menu bar view model construction the app
    /// performs in `ContextBraidApp.init` (M92 pipeline). The runs land in
    /// the xcresult; the budget report carries the process samples above.
    func testXCTMetricsRecordTheLaunchPathModelConstruction() throws {
        let options = XCTMeasureOptions()
        options.iterationCount = 5
        measure(metrics: [XCTMemoryMetric(), XCTCPUMetric(), XCTClockMetric()], options: options) {
            let client = BraidClient(transport: PosixSocketTransport())
            _ = MenuBarViewModel(client: client)
        }
        AppMetricsReport.shared.record([:])
    }
}
