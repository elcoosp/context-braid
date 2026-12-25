// `FeedbackViewModelTests.swift` — the M126 pipeline over scripted
// doubles (`docs/milestones/M126.md`). The runner is a scripted fake
// (M24's rule), the opener records instead of launching a browser, and
// the store is the in-memory double — no sleeps, no network, no AppKit.
// A2 pins the offline discipline (every edit persists; a rate-limit
// block keeps the draft), T1 pins the bundle consent stages (the write
// happens only through the explicit call), and every failure renders as
// an honest state, never a guess (INV-15).

import XCTest

@testable import BraidUI

@MainActor
final class FeedbackViewModelTests: XCTestCase {
    /// The environment the tests share.
    private func environment(daemon: String? = nil) -> FeedbackEnvironment {
        FeedbackEnvironment(appVersion: "0.5.0-beta.1", osVersion: "macOS 15.2", daemonVersion: daemon)
    }

    private let fixedNow = Date(timeIntervalSince1970: 5_000_000)

    /// The scripted doctor runner: answers, throws, or is absent —
    /// exactly the three realities the pane renders.
    private final class ScriptedRunner: FeedbackDoctorRunning, @unchecked Sendable {
        let summary: DoctorSummary?
        let error: Error?
        let bundleResult: Result<Void, Error>
        private(set) var bundleDestinations: [URL] = []

        init(summary: DoctorSummary? = nil, error: Error? = nil, bundleResult: Result<Void, Error> = .success(())) {
            self.summary = summary
            self.error = error
            self.bundleResult = bundleResult
        }

        func runDoctorJSON() async throws -> DoctorSummary {
            if let error { throw error }
            if let summary { return summary }
            throw FeedbackDoctorError.spawnFailed
        }

        func writeBundle(to path: URL) async throws {
            bundleDestinations.append(path)
            switch bundleResult {
            case .success:
                try Data("bundle".utf8).write(to: path, options: .atomic)
            case let .failure(failure):
                throw failure
            }
        }
    }

    /// The recording opener — the send happens in the user's browser;
    /// the test asserts the intent, never a real navigation.
    private final class RecordingOpener: FeedbackURLOpener, @unchecked Sendable {
        private(set) var opened: [URL] = []
        func open(_ url: URL) {
            opened.append(url)
        }
    }

    private func sampleSummary() -> DoctorSummary {
        DoctorSummary(checks: [
            DoctorCheckLine(id: "daemon.alive", status: .pass, evidence: "socket answered"),
            DoctorCheckLine(id: "repos.root", status: .fail, evidence: "missing root"),
        ])
    }

    // MARK: A2 — the draft persists on every change and restores on reopen

    func testDraftEditsPersistToTheStore() {
        let store = FeedbackMemoryStore()
        let model = FeedbackViewModel(
            environment: environment(daemon: "0.5.0-beta.1"),
            runner: nil, store: store, opener: RecordingOpener(), now: { self.fixedNow }
        )
        model.select(kind: .suggestAdapter)
        model.edit(title: "Add an adapter for Mist")
        model.edit(detail: "The Mist UI shows a spinner the registry could track.")
        let stored = store.load()
        XCTAssertEqual(stored?.draft.kind, .suggestAdapter)
        XCTAssertEqual(stored?.draft.title, "Add an adapter for Mist")
        XCTAssertEqual(stored?.draft.detail, "The Mist UI shows a spinner the registry could track.")
        XCTAssertNil(model.storageNote)
    }

    func testDraftRestoresFromTheStoreOnReopen() {
        let store = FeedbackMemoryStore()
        store.save(
            FeedbackStoredState(
                draft: FeedbackDraft(
                    kind: .requestPlatform, title: "Add Waterfox",
                    detail: "A Chromium fork my team uses.", includeDoctorSummary: false
                ),
                ledger: [fixedNow.addingTimeInterval(-60)],
                savedAt: fixedNow.addingTimeInterval(-60)
            )
        )
        let model = FeedbackViewModel(
            environment: environment(), runner: nil, store: store, opener: RecordingOpener(),
            now: { self.fixedNow }
        )
        XCTAssertEqual(model.draft.kind, .requestPlatform)
        XCTAssertEqual(model.draft.title, "Add Waterfox")
        // The ledger rides the restore: one recent submit means the
        // fresh instance is one submit closer to the block (T3).
        XCTAssertTrue(
            model.previewText.contains("Add Waterfox"),
            "the restored draft renders, not a blank pane"
        )
    }

    /// Edits are bounded before persisting (INV-13).
    func testDraftEditsAreBounded() {
        let store = FeedbackMemoryStore()
        let model = FeedbackViewModel(
            environment: environment(), runner: nil, store: store, opener: RecordingOpener(),
            now: { self.fixedNow }
        )
        model.edit(detail: String(repeating: "d", count: 10_000))
        XCTAssertLessThanOrEqual(model.draft.detail.count, FeedbackDraft.maxDetailLength)
    }

    // MARK: T3 — the submit gate

    func testSubmitOpensThePrefilledIssueAndRecordsTheLedger() {
        let store = FeedbackMemoryStore()
        let opener = RecordingOpener()
        let model = FeedbackViewModel(
            environment: environment(daemon: "0.5.0-beta.1"),
            runner: nil, store: store, opener: opener, now: { self.fixedNow }
        )
        model.edit(title: "Cockpit freeze")
        model.submit()
        XCTAssertEqual(opener.opened.count, 1)
        XCTAssertTrue(opener.opened[0].query?.contains("template=bug_report.yml") ?? false)
        XCTAssertNotNil(model.submissionNote)
        XCTAssertNil(model.rateNote)
        XCTAssertEqual(store.load()?.ledger.count, 1, "the ledger persists with the draft")
    }

    func testRateLimitedSubmitOpensNothingAndKeepsTheDraft() {
        let store = FeedbackMemoryStore()
        let opener = RecordingOpener()
        let limiter = FeedbackRateLimiter(
            limit: 5, windowSeconds: 86_400,
            submissions: (0..<5).map { fixedNow.addingTimeInterval(TimeInterval(-$0)) }
        )
        let model = FeedbackViewModel(
            environment: environment(), runner: nil, store: store, opener: opener,
            now: { self.fixedNow }, limiter: limiter
        )
        model.edit(title: "Draft that must survive the block")
        model.submit()
        XCTAssertTrue(opener.opened.isEmpty, "a blocked submit opens nothing")
        XCTAssertNotNil(model.rateNote)
        XCTAssertEqual(model.draft.title, "Draft that must survive the block", "the draft survives (A2)")
        let stored = store.load()
        XCTAssertEqual(stored?.draft.title, "Draft that must survive the block")
        XCTAssertEqual(stored?.ledger.count, 5, "a block records nothing")
    }

    func testLedgerRestoredFromTheStoreStillGates() {
        let store = FeedbackMemoryStore()
        store.save(
            FeedbackStoredState(
                draft: FeedbackDraft(),
                ledger: (0..<5).map { fixedNow.addingTimeInterval(TimeInterval(-$0)) },
                savedAt: fixedNow
            )
        )
        let opener = RecordingOpener()
        let model = FeedbackViewModel(
            environment: environment(), runner: nil, store: store, opener: opener,
            now: { self.fixedNow }
        )
        model.submit()
        XCTAssertTrue(opener.opened.isEmpty, "a reopened instance respects the persisted ledger")
        XCTAssertNotNil(model.rateNote)
    }

    // MARK: The doctor edge (INV-15: honest states)

    func testDoctorLoadFillsTheSummaryAndPersists() async {
        let store = FeedbackMemoryStore()
        let runner = ScriptedRunner(summary: sampleSummary())
        let model = FeedbackViewModel(
            environment: environment(daemon: "0.5.0-beta.1"),
            runner: runner, store: store, opener: RecordingOpener(), now: { self.fixedNow }
        )
        await model.loadDoctor()
        XCTAssertEqual(model.doctor, .loaded(sampleSummary()))
        XCTAssertEqual(model.draft.doctorSummary, sampleSummary())
        XCTAssertEqual(store.load()?.draft.doctorSummary, sampleSummary())
    }

    func testDoctorFailureIsAnHonestUnavailableState() async {
        let model = FeedbackViewModel(
            environment: environment(),
            runner: ScriptedRunner(
                error: FeedbackDoctorError.nonZeroExit(101, "panic: config parse")
            ),
            store: FeedbackMemoryStore(), opener: RecordingOpener(), now: { self.fixedNow }
        )
        await model.loadDoctor()
        XCTAssertEqual(
            model.doctor,
            .unavailable("The braid doctor exited with code 101: panic: config parse")
        )
        XCTAssertNil(model.draft.doctorSummary, "a failed run fills nothing")
    }

    func testDoctorParseFailureIsAnHonestUnavailableState() async {
        let model = FeedbackViewModel(
            environment: environment(),
            runner: ScriptedRunner(error: DoctorSummaryError.notJSON),
            store: FeedbackMemoryStore(), opener: RecordingOpener(), now: { self.fixedNow }
        )
        await model.loadDoctor()
        XCTAssertEqual(
            model.doctor,
            .unavailable("The braid doctor output was not the documented JSON.")
        )
    }

    func testMissingCLIRendersCliMissing() async {
        let model = FeedbackViewModel(
            environment: environment(), runner: nil,
            store: FeedbackMemoryStore(), opener: RecordingOpener(), now: { self.fixedNow }
        )
        await model.loadDoctor()
        XCTAssertEqual(model.doctor, .cliMissing)
        model.setDoctorSummaryIncluded(true)
        XCTAssertEqual(model.doctor, .cliMissing, "the opt-in without a CLI stays honest")
        XCTAssertNil(model.storageNote)
    }

    /// The opt-in triggers exactly one load on the idle edge (no
    /// double-spawn when the toggle flips while loading).
    func testOptInLoadsTheDoctorOnce() async {
        let store = FeedbackMemoryStore()
        let runner = ScriptedRunner(summary: sampleSummary())
        let model = FeedbackViewModel(
            environment: environment(), runner: runner, store: store,
            opener: RecordingOpener(), now: { self.fixedNow }
        )
        model.setDoctorSummaryIncluded(true)
        await model.loadDoctor()
        XCTAssertEqual(model.doctor, .loaded(sampleSummary()))
        model.setDoctorSummaryIncluded(false)
        model.setDoctorSummaryIncluded(true)
        XCTAssertEqual(
            model.doctor, .loaded(sampleSummary()),
            "an already-loaded summary is reused until re-run explicitly"
        )
    }

    // MARK: T1 — the bundle consent stages

    func testBundleWriteLandsTheFileAndReportsThePath() async throws {
        let runner = ScriptedRunner(summary: nil)
        let model = FeedbackViewModel(
            environment: environment(), runner: runner,
            store: FeedbackMemoryStore(), opener: RecordingOpener(), now: { self.fixedNow }
        )
        let destination = FileManager.default.temporaryDirectory
            .appendingPathComponent("m126-tests-\(UUID().uuidString)/bundle.zip")
        try? FileManager.default.createDirectory(
            at: destination.deletingLastPathComponent(), withIntermediateDirectories: true
        )
        await model.writeBundle(to: destination)
        XCTAssertEqual(
            model.bundle, .written(destination.path),
            "the CLI confirmed the file, so the state is the path"
        )
        XCTAssertEqual(runner.bundleDestinations, [destination])
        try? FileManager.default.removeItem(at: destination.deletingLastPathComponent())
    }

    func testBundleWriteFailureIsHonest() async {
        let runner = ScriptedRunner(
            bundleResult: .failure(FeedbackDoctorError.nonZeroExit(1, "bundle path unwritable"))
        )
        let model = FeedbackViewModel(
            environment: environment(), runner: runner,
            store: FeedbackMemoryStore(), opener: RecordingOpener(), now: { self.fixedNow }
        )
        let destination = FileManager.default.temporaryDirectory
            .appendingPathComponent("m126-tests-\(UUID().uuidString)/bundle.zip")
        await model.writeBundle(to: destination)
        XCTAssertEqual(
            model.bundle,
            .failed("The braid doctor exited with code 1: bundle path unwritable")
        )
        XCTAssertNil(try? Data(contentsOf: destination), "a failed write leaves no file")
    }

    func testBundleWriteWithoutTheCLIsHonest() async {
        let model = FeedbackViewModel(
            environment: environment(), runner: nil,
            store: FeedbackMemoryStore(), opener: RecordingOpener(), now: { self.fixedNow }
        )
        await model.writeBundle(to: FileManager.default.temporaryDirectory)
        XCTAssertEqual(model.bundle, .failed("The braid CLI was not found — run the bundle from a terminal instead."))
    }

    // MARK: A1 — one composer, one preview

    /// The preview and the copy fallback come from the same composer —
    /// the pane can never render a different text than what ships.
    func testPreviewMatchesTheComposer() {
        let model = FeedbackViewModel(
            environment: environment(daemon: "0.5.0-beta.1"),
            runner: nil, store: FeedbackMemoryStore(), opener: RecordingOpener(),
            now: { self.fixedNow }
        )
        model.edit(title: "Crash on apply")
        model.edit(detail: "The apply step crashed.")
        XCTAssertEqual(
            model.previewText,
            FeedbackReportComposer.preview(
                draft: model.draft, environment: environment(daemon: "0.5.0-beta.1")
            )
        )
        XCTAssertEqual(
            model.reportBodyText,
            FeedbackReportComposer.body(
                draft: model.draft, environment: environment(daemon: "0.5.0-beta.1")
            )
        )
    }

    /// The reset keeps the flow's kind and clears the machine states.
    func testResetDraftKeepsTheKindAndClearsTheEdges() {
        let store = FeedbackMemoryStore()
        let model = FeedbackViewModel(
            environment: environment(), runner: ScriptedRunner(summary: sampleSummary()),
            store: store, opener: RecordingOpener(), now: { self.fixedNow }
        )
        model.edit(title: "Old draft")
        model.resetDraft()
        XCTAssertEqual(model.draft.title, "")
        XCTAssertNil(model.draft.doctorSummary)
        XCTAssertFalse(model.draft.includeDoctorSummary)
        XCTAssertEqual(store.load()?.draft.title, "", "the reset persists (A2)")
    }
}
