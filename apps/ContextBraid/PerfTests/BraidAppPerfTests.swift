// `BraidAppPerfTests.swift` — the app's XCTest metrics bundle (M128 T1,
// `docs/milestones/M128.md`: "Instruments/XCTest metrics for launch,
// memory, CPU, energy; CI gates against budgets").
//
// Hosted tests: the bundle loads into the real app process (`TEST_HOST` =
// ContextBraid.app), so the XCTest metric classes (`XCTMemoryMetric`,
// `XCTCPUMetric`, `XCTClockMetric`) record the launch-path workload into
// the xcresult. The budget report itself is measured against a standalone
// app process by `scripts/measure-app-metrics.sh` (no XCTest harness
// overhead), and `budgets --check-app` gates that report against
// `perf/budgets.toml` in the CI `app-budgets` job.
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
        XCTAssertLessThan(
            ms, 60_000,
            "sanity ceiling only — the 500 ms budget is the gate's (M128 A1)"
        )
    }

    /// The plan's resident-memory budget: "App RSS / idle CPU < 80 MB /
    /// < 0.3 %" (ROADMAP §6, M128 T1). Checks the process sample path still
    /// works; the budget number comes from the standalone measurement.
    func testResidentMemoryIsSampledForTheBudgetGate() throws {
        let info = try XCTUnwrap(
            sampleTaskInfo(),
            "proc_pidinfo(PROC_PIDTASKINFO) must describe the app process"
        )
        let mb = Double(info.residentBytes) / (1_024 * 1_024)
        XCTAssertGreaterThan(mb, 0, "a live process has a positive footprint")
    }

    /// The plan's idle-CPU budget (M128 T1): the app's CPU-time delta over
    /// a five-second idle window (the metric is defined over an idle
    /// window; a shorter one is noise-dominated). Checks the sample path
    /// still works; the budget number comes from the standalone measurement.
    func testIdleCpuIsSampledForTheBudgetGate() throws {
        let start = try XCTUnwrap(sampleTaskInfo(), "baseline CPU sample")
        Thread.sleep(forTimeInterval: 5)
        let end = try XCTUnwrap(sampleTaskInfo(), "closing CPU sample")
        let cpuDelta = max(0, end.cpuSeconds - start.cpuSeconds)
        let percent = cpuDelta / 5.0 * 100.0
        XCTAssertGreaterThanOrEqual(percent, 0, "CPU time cannot move backwards")
    }

    /// The plan's "XCTest metrics" pass (M128 T1): `measure(metrics:)` with
    /// `XCTMemoryMetric`/`XCTCPUMetric`/`XCTClockMetric` over a real
    /// launch-path workload — the menu bar view model construction the app
    /// performs in `ContextBraidApp.init` (M92 pipeline). The runs land in
    /// the xcresult; the budget report comes from the standalone measurement.
    func testXCTMetricsRecordTheLaunchPathModelConstruction() throws {
        let options = XCTMeasureOptions()
        options.iterationCount = 5
        measure(metrics: [XCTMemoryMetric(), XCTCPUMetric(), XCTClockMetric()], options: options) {
            let client = BraidClient(transport: PosixSocketTransport())
            _ = MenuBarViewModel(client: client)
        }
    }
}
