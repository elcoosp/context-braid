// `InteractionLatencyTests.swift` — the M124 T3/A1 interaction-latency
// harness (`docs/milestones/M124.md`). Two layers:
//
// 1. Scripted-clock pins: the p95 math, the rolling window and the
//    budget verdicts are exact, deterministic asserts (M24's fake rule).
// 2. The real-pipeline measurement: the live cockpit view model over the
//    M90 fake, driven through 40 real selection spans on the monotonic
//    clock, p95 asserted against the A1 budget ("Interaction latency
//    p95 < 50 ms for list navigation" — `docs/milestones/M124.md`). This
//    is the measurable acceptance the row asks for; CI runs it on the
//    macOS leg (`swift test`), where the app's own pipeline executes.
//
// Documented deviation: the paint half of input → paint needs an
// in-process UI test in the `ContextBraid` scheme (macOS, Xcode); the
// view-model pipeline this harness measures is the app-owned half (the
// state the window projects synchronously, M93 T3).

import XCTest

@testable import BraidClient
@testable import BraidUI

@MainActor
final class InteractionLatencyTests: XCTestCase {
    /// A stepped monotonic-ms clock the tests advance by hand.
    private final class Clock: @unchecked Sendable {
        var now: UInt64 = 5_000
        func tick(_ ms: UInt64) { now += ms }
    }

    // MARK: Scripted pins

    func testSampleDurationIsTheSpanBetweenBeginAndEnd() {
        let clock = Clock()
        let recorder = InteractionLatency(nowMs: { clock.now })
        recorder.begin(.action)
        clock.tick(12)
        recorder.end(.action)
        XCTAssertEqual(recorder.samples(for: .action).first?.durationMs, 12)
        XCTAssertEqual(recorder.p95Ms(for: .action), 12)
    }

    func testNearestRankP95OverTwentyScriptedSamples() {
        let clock = Clock()
        let recorder = InteractionLatency(window: 32, nowMs: { clock.now })
        // Durations 1…20 ms, one span each: p95 (nearest-rank, n=20) is
        // the 19th smallest = 19 ms.
        for duration in 1...20 {
            recorder.begin(.listNavigation)
            clock.tick(UInt64(duration))
            recorder.end(.listNavigation)
        }
        XCTAssertEqual(recorder.samples(for: .listNavigation).count, 20)
        XCTAssertEqual(recorder.p95Ms(for: .listNavigation), 19)
    }

    func testRollingWindowKeepsTheNewestSamples() {
        let clock = Clock()
        let recorder = InteractionLatency(window: 4, nowMs: { clock.now })
        for _ in 0..<6 {
            recorder.begin(.action)
            clock.tick(2)
            recorder.end(.action)
            clock.tick(1)
        }
        XCTAssertEqual(recorder.samples(for: .action).count, 4, "the window caps")
    }

    func testNestedBeginReplacesTheOpenSpanAndEndRecordsOnce() {
        let clock = Clock()
        let recorder = InteractionLatency(nowMs: { clock.now })
        recorder.begin(.action)
        clock.tick(5)
        recorder.begin(.action)
        clock.tick(7)
        recorder.end(.action)
        recorder.end(.action)
        XCTAssertEqual(recorder.samples(for: .action).count, 1, "a kind never nests")
        XCTAssertEqual(recorder.samples(for: .action).first?.durationMs, 7)
    }

    func testBudgetVerdictsFlipOnlyWhenOverTheA1Budget() {
        let clock = Clock()
        let recorder = InteractionLatency(nowMs: { clock.now })
        recorder.begin(.listNavigation)
        clock.tick(49)
        recorder.end(.listNavigation)
        recorder.begin(.action)
        clock.tick(100)
        recorder.end(.action)
        XCTAssertTrue(recorder.withinBudget(), "at the budget boundary is still ok")
        let report = recorder.budgetReport()
        XCTAssertEqual(report.count, 2, "every measured kind reports")
        XCTAssertTrue(report.contains("list navigation p95 49 ms / budget 50 ms — ok"))
        XCTAssertTrue(report.contains("action p95 100 ms / budget 100 ms — ok"))

        recorder.begin(.listNavigation)
        clock.tick(51)
        recorder.end(.listNavigation)
        XCTAssertFalse(recorder.withinBudget(), "51 ms breaks the A1 list-navigation budget")
        XCTAssertTrue(recorder.budgetReport().contains("list navigation p95 51 ms / budget 50 ms — over"))
    }

    func testEmptyKindsNeitherPassNorFail() {
        let recorder = InteractionLatency(nowMs: { 0 })
        XCTAssertTrue(recorder.withinBudget())
        XCTAssertNil(recorder.p95Ms(for: .action))
        XCTAssertTrue(recorder.budgetReport().isEmpty)
    }

    // MARK: The real-pipeline harness (A1)

    /// The capabilities answer the fake stages (the M23 handshake).
    private func capabilities() -> SessionCapabilities {
        SessionCapabilities(
            compatibility: nil,
            daemon_version: "0.5.0-beta.1",
            events: ["dashboard.updated"],
            features: [],
            heartbeat_ms: 15_000,
            max_frame: 4_194_304,
            protocol: "v2",
            server_time_ms: 1
        )
    }

    /// One live project with a working web tab.
    private func project(_ name: String) -> ProjectWorkspace {
        ProjectWorkspace(
            repo_name: name,
            repo_path: "/repos/\(name)",
            tabs: [
                TabContextPayload(
                    browser: "chrome",
                    window_id: 1,
                    tab_id: 2,
                    url: "https://claude.ai/chat/\(name)",
                    title: "Working on \(name)",
                    context_snippet: "",
                    status: .working,
                    updated_at_ms: 1
                )
            ],
            has_alert: false,
            git_branch: "feat/\(name)"
        )
    }

    /// T3's harness: 40 real selection spans through the live pipeline
    /// (fake → view model → derivation), p95 judged against the A1
    /// 50 ms list-navigation budget.
    func testListNavigationP95StaysWithinTheA1Budget() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(dashboard: DashboardPayload(
            projects: [project("alpha"), project("beta"), project("gamma")],
            sessions: nil
        ))
        let model = CockpitViewModel(client: fake)
        await model.start(clientVersion: CockpitViewModel.defaultClientVersion, socketPath: "/tmp/unused.sock")
        XCTAssertEqual(model.state.emptyState, .populated)

        for _ in 0..<40 {
            model.moveSelection(.moveDown)
            model.moveSelection(.moveUp)
        }

        let samples = model.latency.samples(for: .listNavigation)
        XCTAssertEqual(samples.count, 32, "the rolling window caps the samples (INV-13)")
        let p95 = try XCTUnwrap(model.latency.p95Ms(for: .listNavigation))
        XCTAssertLessThanOrEqual(
            Int(p95), CockpitInteractionKind.listNavigation.budgetMs,
            "A1: list-navigation p95 \(p95) ms must stay within \(CockpitInteractionKind.listNavigation.budgetMs) ms"
        )
        XCTAssertTrue(model.latency.withinBudget())
    }
}
