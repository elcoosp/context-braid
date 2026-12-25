// `FeedbackStateTests.swift` — the M126 decision-core tests
// (`docs/milestones/M126.md`). The acceptance criteria are pinned before
// the wire: A1 ("Reports include no content by default; the preview
// shows exactly what will be shared") rides the composer tests — there
// is no content field at all and the doctor summary rides only the
// opt-in — and the preview and the issue prefill answer through the same
// composer, never a second rendering. The doctor parser is bounded and
// total over the daemon's documented `CheckResult` shape (INV-11), and
// the rate limiter is the T3 spam-safety core.

import XCTest

@testable import BraidUI

final class FeedbackStateTests: XCTestCase {
    /// The test environment (the app renders Bundle/ProcessInfo into it).
    private func environment(daemon: String? = nil) -> FeedbackEnvironment {
        FeedbackEnvironment(appVersion: "0.5.0-beta.1", osVersion: "macOS 15.2", daemonVersion: daemon)
    }

    // MARK: A1 — the preview shows exactly what will be shared

    /// An untouched draft shares only the environment lines: no doctor
    /// section, no content fields (the struct has none), an honest
    /// "not answered" for the daemon (INV-15).
    func testEmptyDraftSharesOnlyTheEnvironment() {
        let draft = FeedbackDraft()
        let text = FeedbackReportComposer.preview(draft: draft, environment: environment())
        XCTAssertTrue(text.contains("ContextBraid: 0.5.0-beta.1"))
        XCTAssertTrue(text.contains("OS: macOS 15.2"))
        XCTAssertTrue(text.contains("Daemon: not answered"))
        XCTAssertTrue(text.contains("(no description given)"))
        XCTAssertFalse(text.contains("Doctor summary"))
        XCTAssertFalse(text.contains("evidence"))
    }

    /// The doctor summary is shared only with the opt-in (A1), and then
    /// exactly as the doctor answered — the shared lines are the parsed
    /// checks, one per line, nothing appended.
    func testDoctorSummaryRidesOnlyTheOptIn() {
        let summary = DoctorSummary(checks: [
            DoctorCheckLine(id: "daemon.alive", status: .pass, evidence: "socket answered"),
            DoctorCheckLine(id: "tcc.screen_capture", status: .skipped, evidence: "not answerable here"),
        ])
        let included = FeedbackDraft(
            detail: "The cockpit froze.", includeDoctorSummary: true, doctorSummary: summary
        )
        let withSummary = FeedbackReportComposer.body(
            draft: included, environment: environment(daemon: "0.5.0-beta.1")
        )
        XCTAssertTrue(withSummary.contains("## Doctor summary (opted in)"))
        XCTAssertTrue(withSummary.contains("daemon.alive: pass — socket answered"))
        XCTAssertTrue(withSummary.contains("Daemon: 0.5.0-beta.1"))

        // The same draft with the opt-in off shares no machine data —
        // the summary is present but rendered nowhere.
        let excluded = FeedbackDraft(
            detail: "The cockpit froze.", includeDoctorSummary: false, doctorSummary: summary
        )
        let withoutSummary = FeedbackReportComposer.body(
            draft: excluded, environment: environment()
        )
        XCTAssertFalse(withoutSummary.contains("Doctor summary"))
        XCTAssertFalse(withoutSummary.contains("daemon.alive"))
    }

    /// The preview and the issue prefill answer through the same
    /// composer: the URL's body query item is byte-identical to the
    /// preview's body (A1: "the preview shows exactly what will be
    /// shared").
    func testIssueURLBodyMatchesThePreview() throws {
        let draft = FeedbackDraft(
            kind: .reportProblem, title: "Cockpit freeze on reconnect",
            detail: "Steps: open the cockpit, kill the daemon.", includeDoctorSummary: false
        )
        let env = environment(daemon: "0.5.0-beta.1")
        let url = try XCTUnwrap(FeedbackReportComposer.issueURL(draft: draft, environment: env))
        XCTAssertTrue(url.absoluteString.hasPrefix(FeedbackReportComposer.issueBase))
        let components = try XCTUnwrap(URLComponents(url: url, resolvingAgainstBaseURL: false))
        let items = try XCTUnwrap(components.queryItems)
        XCTAssertEqual(items.first(where: { $0.name == "template" })?.value, "bug_report.yml")
        XCTAssertEqual(items.first(where: { $0.name == "title" })?.value, "Cockpit freeze on reconnect")
        let body = try XCTUnwrap(items.first(where: { $0.name == "body" })?.value)
        XCTAssertEqual(
            body, FeedbackReportComposer.body(draft: draft, environment: env),
            "the prefill carries the exact preview body"
        )
    }

    /// Each flow prefills its own template (T2): the three file names
    /// under `.github/ISSUE_TEMPLATE/`.
    func testKindTemplatesMatchTheShippedFiles() {
        XCTAssertEqual(FeedbackKind.reportProblem.template, "bug_report.yml")
        XCTAssertEqual(FeedbackKind.suggestAdapter.template, "adapter_request.yml")
        XCTAssertEqual(FeedbackKind.requestPlatform.template, "platform_request.yml")
        XCTAssertEqual(FeedbackKind.allCases.count, 3)
    }

    /// The subject falls back to the kind's honest placeholder and is
    /// bounded.
    func testSubjectIsBoundedAndHonest() {
        var draft = FeedbackDraft(kind: .suggestAdapter)
        XCTAssertEqual(FeedbackReportComposer.subject(draft: draft), "Suggest an adapter")
        draft.title = String(repeating: "t", count: 200)
        XCTAssertEqual(FeedbackReportComposer.subject(draft: draft).count, FeedbackDraft.maxTitleLength)
    }

    // MARK: The doctor answer parser (INV-10/INV-11)

    /// The documented wire shape (`CheckResult`, serde lowercase) parses
    /// into the summary; a failure makes it not-green while warns stay
    /// visible (INV-15, the Raycast precedent).
    func testDoctorSummaryParsesTheDocumentedShape() throws {
        let raw = """
        [
          {"id":"daemon.alive","status":"pass","evidence":"socket answered","remedy_id":null},
          {"id":"logs.permissions","status":"warn","evidence":"world-readable","remedy_id":"remedy.logs"},
          {"id":"tcc.accessibility","status":"fail","evidence":"denied","remedy_id":"remedy.tcc.ax"},
          {"id":"binary.signature","status":"skipped","evidence":"codesign unavailable","remedy_id":null}
        ]
        """
        let summary = try DoctorSummary.parse(raw)
        XCTAssertEqual(summary.checks.count, 4)
        XCTAssertFalse(summary.green, "a failure is never green")
        XCTAssertEqual(summary.failedIDs, ["tcc.accessibility"])
        XCTAssertEqual(summary.warnedIDs, ["logs.permissions"])
        XCTAssertTrue(summary.sharedText.contains("tcc.accessibility: fail — denied"))
    }

    /// An all-green run is green (warns keep it visible but honest).
    func testDoctorSummaryGreenMeansZeroFailures() throws {
        let raw = """
        [{"id":"daemon.alive","status":"pass","evidence":"ok","remedy_id":null},
         {"id":"disk.space","status":"warn","evidence":"12 GB free","remedy_id":"remedy.disk"}]
        """
        let summary = try DoctorSummary.parse(raw)
        XCTAssertTrue(summary.green)
        XCTAssertEqual(summary.warnedIDs, ["disk.space"])
    }

    /// Hostile input is a coded rejection, never a guess (INV-11).
    func testDoctorSummaryRejectsHostileInput() {
        XCTAssertThrowsError(try DoctorSummary.parse("   ")) { error in
            XCTAssertEqual(error as? DoctorSummaryError, .empty)
        }
        XCTAssertThrowsError(
            try DoctorSummary.parse(String(repeating: "x", count: DoctorSummary.maxInputBytes + 1))
        ) { error in
            XCTAssertEqual(error as? DoctorSummaryError, .tooLarge)
        }
        XCTAssertThrowsError(try DoctorSummary.parse("not json")) { error in
            XCTAssertEqual(error as? DoctorSummaryError, .notJSON)
        }
        XCTAssertThrowsError(
            try DoctorSummary.parse(#"[{"id":"x","status":"exploded","evidence":"e"}]"#)
        ) { error in
            XCTAssertEqual(error as? DoctorSummaryError, .unknownStatus("exploded"))
        }
        XCTAssertThrowsError(
            try DoctorSummary.parse(#"[{"id":"x","status":"pass"}]"#)
        ) { error in
            XCTAssertEqual(error as? DoctorSummaryError, .malformedEntry)
        }
    }

    /// INV-13: a hostile answer is truncated to the bound, never
    /// rendered or shared in full.
    func testDoctorSummaryTruncatesToTheBound() throws {
        let entries = (0..<100).map { index -> String in
            "{\"id\":\"check.\(index)\",\"status\":\"pass\",\"evidence\":\"e\",\"remedy_id\":null}"
        }
        let raw = "[" + entries.joined(separator: ",") + "]"
        let summary = try DoctorSummary.parse(raw)
        XCTAssertEqual(summary.checks.count, DoctorSummary.maxChecks)
        XCTAssertEqual(summary.checks.first?.id, "check.0")
    }

    // MARK: T3 — the rate-limit core

    /// Five submits fill the day's allowance; the sixth is blocked with
    /// the honest retry time, and the window frees a slot again (the
    /// ledger prunes itself — INV-13).
    func testRateLimiterBlocksAndRecovers() {
        let start = Date(timeIntervalSince1970: 1_000_000)
        var limiter = FeedbackRateLimiter(limit: 5, windowSeconds: 86_400)
        for offset in 0..<5 {
            XCTAssertEqual(limiter.verdict(now: start.addingTimeInterval(TimeInterval(offset))), .allowed)
            limiter.record(now: start.addingTimeInterval(TimeInterval(offset)))
        }
        XCTAssertEqual(
            limiter.verdict(now: start.addingTimeInterval(3_600)),
            .blocked(retryAfterSeconds: 82_800),
            "the oldest entry's expiry frees the next slot"
        )
        XCTAssertEqual(limiter.submissions.count, 5)
        XCTAssertEqual(
            limiter.verdict(now: start.addingTimeInterval(86_401)),
            .allowed,
            "a day later the window is empty again"
        )
    }

    /// Recording after a block prunes to the limit (the ledger never
    /// grows past the window's entries).
    func testRateLimiterLedgerStaysBounded() {
        let start = Date(timeIntervalSince1970: 2_000_000)
        var limiter = FeedbackRateLimiter(limit: 3, windowSeconds: 100)
        for offset in 0..<10 {
            limiter.record(now: start.addingTimeInterval(TimeInterval(offset) * 10))
        }
        XCTAssertLessThanOrEqual(limiter.submissions.count, 3)
        // The pruned ledger keeps the newest three entries (70/80/90),
        // so the very next second is still inside the full window.
        XCTAssertEqual(
            limiter.verdict(now: start.addingTimeInterval(101)),
            .blocked(retryAfterSeconds: 69),
            "the oldest kept entry (70) expires at 170"
        )
        // After it expires the window holds two entries — allowed again.
        XCTAssertEqual(limiter.verdict(now: start.addingTimeInterval(171)), .allowed)
    }
}
