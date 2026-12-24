// `OnboardingStateTests.swift` — the M119 step machine over the pure core
// (`docs/milestones/M119.md`). The acceptance criteria are pinned verbatim:
//
// - A1: "Time-to-first-notification < 5 minutes for a new user in
//   usability tests." The machine-level bound the stopwatch claim rides:
//   every step before the notification test is skippable, so a fresh user
//   can reach the test within a small, asserted tap budget.
// - A2: "Every step is skippable and re-enterable from Settings."
// - T3: "Accessible, localized, resumable." — resumability pins as the
//   snapshot round trip the store persists.

import BraidClient
import XCTest

@testable import BraidUI

final class OnboardingStateTests: XCTestCase {
    // MARK: A2 — every step skippable

    /// A2 ("Every step is skippable and re-enterable from Settings"): a
    /// fresh user can skip every step and the flow still completes — no
    /// step is a hard gate, so nothing can trap a first run.
    func testEveryStepIsSkippableAndTheFlowStillCompletes() {
        var state = OnboardingState.fresh

        for step in OnboardingStep.allCases {
            state.skip(step)
        }

        XCTAssertTrue(state.isComplete, "A2: skipping every step completes the flow")
        for step in OnboardingStep.allCases {
            XCTAssertEqual(state.record(for: step)?.state, .skipped, "\(step) recorded the skip")
        }
    }

    /// A2: skipping a step that is not current is still recorded (the
    /// flow is a checklist, not a pager with hidden steps) — but progress
    /// never invents a completion (INV-15): only explicit user actions
    /// land records.
    func testSkipRecordsTheNamedStepOnly() {
        var state = OnboardingState.fresh

        state.skip(.browsers)

        XCTAssertEqual(state.record(for: .browsers)?.state, .skipped)
        XCTAssertNil(state.record(for: .welcome), "no other step moved")
        XCTAssertEqual(state.currentStep, .welcome, "the flow resumes at the first pending step")
    }

    // MARK: A2 — re-enterable from Settings

    /// A2 ("re-enterable from Settings"): a completed step flips back to
    /// pending and the flow re-serves it; the other records stay put.
    func testReenterResetsExactlyTheNamedStep() {
        var state = OnboardingState.fresh
        state.complete(.welcome)
        state.skip(.privacy)

        state.reenter(.privacy)

        XCTAssertEqual(state.record(for: .welcome)?.state, .completed, "other records untouched")
        XCTAssertNil(state.record(for: .privacy), "the re-entered step is pending again")
        XCTAssertEqual(state.currentStep, .privacy, "the flow jumps back to it")
        XCTAssertFalse(state.isComplete)
    }

    // MARK: A1 — the bounded path to the first notification

    /// A1 ("Time-to-first-notification < 5 minutes for a new user in
    /// usability tests"): the deterministic machine bound the stopwatch
    /// claim rides — every step before the notification test is skippable
    /// (so a fresh user walks straight to it) and the tap budget from
    /// fresh state to the test stays small (welcome, the skips, the test
    /// itself).
    func testFreshUserReachesTheNotificationTestWithinTheBoundedFlow() throws {
        let index = try XCTUnwrap(
            OnboardingState.steps.firstIndex(of: .notificationTest),
            "the flow carries the notification test step"
        )
        let touches = OnboardingState.touchesFromFreshTo(.notificationTest)

        XCTAssertLessThanOrEqual(
            touches, 8,
            "A1: the notification test stays within a bounded tap budget"
        )
        XCTAssertEqual(touches, index + 1, "the budget is the step position, not a guess")

        // The machine honors the bound: skipping each earlier step in
        // turn lands the flow on the notification test without any
        // completion in between.
        var state = OnboardingState.fresh
        for step in OnboardingState.steps where step != .notificationTest {
            state.skip(step)
        }
        XCTAssertEqual(state.currentStep, .notificationTest, "A1: skips reach the test")
    }

    // MARK: T3 — resumable

    /// T3 ("Accessible, localized, resumable"): the snapshot round trip
    /// restores partial progress — the exact resumability the
    /// `OnboardingProgressStore` persists across launches.
    func testSnapshotRoundTripRestoresPartialProgress() throws {
        var state = OnboardingState.fresh
        state.complete(.welcome)
        state.skip(.privacy)

        let restored = try OnboardingState(snapshot: state.snapshot())

        XCTAssertEqual(restored, state, "the persisted snapshot is the flow's state")
        XCTAssertEqual(restored.currentStep, .repoRoots, "the flow resumes where it stopped")
    }

    /// T3: an empty snapshot restores the fresh flow (first launch); an
    /// unknown future step in the snapshot is dropped, never guessed
    /// (INV-15).
    func testSnapshotDecodesLeniently() throws {
        let fresh = try OnboardingState(snapshot: nil)
        XCTAssertEqual(fresh, .fresh)

        let legacy = """
        {"version":1,"records":{"retired_step":{"state":"completed"}},"extra":true}
        """.data(using: .utf8)!
        let decoded = try JSONDecoder().decode(OnboardingSnapshot.self, from: legacy)
        let restored = try OnboardingState(snapshot: decoded)
        XCTAssertNil(restored.record(for: .welcome), "unknown steps never resurrect")
        XCTAssertTrue(restored.records.isEmpty)
    }

    // MARK: T1 — extension install links per detected browser

    /// T1 ("browsers/extension install links per detected browser"): the
    /// store families get their store link (the real store roots — the
    /// repo carries no public listing slug, so the copy says "search for
    /// ContextBraid"); Safari ships the extension natively (no external
    /// store) and answers nil — guidance, not a dead link.
    func testExtensionInstallLinksCoverTheBrowserFamilies() throws {
        let chrome = try XCTUnwrap(OnboardingInstallLinks.extensionInstallLink(forBrowserId: "chrome"))
        XCTAssertEqual(chrome, URL(string: "https://chromewebstore.google.com"), "Chromium family rides the Chrome Web Store")
        let brave = try XCTUnwrap(OnboardingInstallLinks.extensionInstallLink(forBrowserId: "brave"))
        XCTAssertEqual(brave, chrome, "the Chromium forks share the Web Store")
        let firefox = try XCTUnwrap(OnboardingInstallLinks.extensionInstallLink(forBrowserId: "firefox"))
        XCTAssertEqual(firefox, URL(string: "https://addons.mozilla.org"), "Firefox family rides AMO")
        let edge = try XCTUnwrap(OnboardingInstallLinks.extensionInstallLink(forBrowserId: "edge"))
        XCTAssertEqual(edge, URL(string: "https://microsoftedge.microsoft.com/addons"), "Edge rides its store")
        let opera = try XCTUnwrap(OnboardingInstallLinks.extensionInstallLink(forBrowserId: "opera"))
        XCTAssertEqual(opera, URL(string: "https://addons.opera.com"), "Opera rides its store")
        XCTAssertNil(
            OnboardingInstallLinks.extensionInstallLink(forBrowserId: "safari"),
            "Safari ships the extension in-app; no external store link"
        )
    }

    /// T2 ("Sample demo mode with fake data so the UI can be explored
    /// before sessions exist"): the demo flow is a real fresh flow — the
    /// demo-ness lives in the client staging, never in a faked state.
    func testDemoStateIsARealFreshFlow() {
        XCTAssertEqual(OnboardingState.demo, .fresh)
    }
}
