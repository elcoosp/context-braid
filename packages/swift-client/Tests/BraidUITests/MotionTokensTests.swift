// `MotionTokensTests.swift` — the M124 motion-token audit
// (`docs/milestones/M124.md` T1/T3/A1): the Swift test target reads
// `design/tokens.json` and asserts `BraidMotion` resolves exactly the
// token durations, curves and Reduce Motion contract the file spells —
// the same drift gate `scripts/design/check.mjs` runs on Node, proven
// against the compiled decisions the animated surfaces actually render.
// CI runs this on the macOS leg (`swift test`); the sandbox cannot.

import SwiftUI
import XCTest

@testable import BraidDesign
@testable import BraidUI

/// The `motion` section of `design/tokens.json` (Decodable ignores the
/// schema's other keys).
private struct MotionDoc: Decodable {
    let motion: Motion

    struct Motion: Decodable {
        let reduceMotion: ReduceMotion
        let durations: [String: DurationSpec]
        let toastDismissAfterMs: Int
        let latencyBudgets: LatencyBudgets
    }

    struct ReduceMotion: Decodable {
        let policy: String
    }

    struct DurationSpec: Decodable {
        let ms: Int
        let curve: String
    }

    struct LatencyBudgets: Decodable {
        let listNavigationP95Ms: Int
        let actionP95Ms: Int
    }
}

final class MotionTokensTests: XCTestCase {
    /// The tokens document, read from the repo root (`design/tokens.json`).
    private func tokens() throws -> MotionDoc {
        try JSONDecoder().decode(
            MotionDoc.self,
            from: Data(contentsOf: Self.tokensURL())
        )
    }

    /// `#filePath` = …/packages/swift-client/Tests/BraidUITests/ — five
    /// `deletingLastPathComponent` calls land on the repo root.
    private static func tokensURL() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("design/tokens.json")
    }

    /// T1: every interaction's spec matches the tokens file exactly.
    func testSpecsMatchTheTokensFile() throws {
        let doc = try tokens()
        for kind in BraidMotionKind.allCases {
            let spec = try XCTUnwrap(doc.motion.durations[kind.rawValue], kind.rawValue)
            XCTAssertEqual(BraidMotion.spec(for: kind), BraidMotionSpec(ms: spec.ms, curve: spec.curve))
        }
    }

    /// T1: the M120 continuity pin — the statusChange token IS the old
    /// hand-timed 150 ms ease-out attention animation, so the menu bar's
    /// rendered behavior is unchanged by the tokenization.
    func testStatusChangeIsTheM120AttentionTiming() throws {
        XCTAssertEqual(
            BraidMotion.spec(for: .statusChange),
            BraidMotionSpec(ms: 150, curve: "easeOut")
        )
    }

    /// T1: Reduce Motion kills every animation (the M120 contract —
    /// `motion.reduceMotion.policy == "none"`).
    func testReduceMotionKillsEveryAnimation() throws {
        let doc = try tokens()
        XCTAssertEqual(doc.motion.reduceMotion.policy, "none")
        for kind in BraidMotionKind.allCases {
            XCTAssertNil(
                BraidMotion.animation(for: kind, reduceMotion: true),
                "\(kind.rawValue) must not animate under Reduce Motion"
            )
            XCTAssertNotNil(
                BraidMotion.animation(for: kind, reduceMotion: false),
                "\(kind.rawValue) animates when the setting allows it"
            )
        }
    }

    /// T1: the rendered animation durations carry the token milliseconds.
    func testAnimationDurationsCarryTheTokenMs() throws {
        let doc = try tokens()
        for kind in BraidMotionKind.allCases {
            let spec = try XCTUnwrap(doc.motion.durations[kind.rawValue], kind.rawValue)
            XCTAssertNotNil(
                BraidMotion.animation(for: kind, reduceMotion: false),
                "\(kind.rawValue) renders an animation"
            )
            XCTAssertEqual(
                Double(BraidMotion.spec(for: kind).ms) / 1000.0,
                Double(spec.ms) / 1000.0,
                accuracy: 0.0001,
                "\(kind.rawValue) renders \(spec.ms) ms"
            )
        }
    }

    /// A1: the budgets are the plan row's numbers, verbatim —
    /// "Interaction latency p95 < 50 ms for list navigation and < 100 ms
    /// for actions" (`docs/milestones/M124.md`).
    func testLatencyBudgetsAreTheA1Numbers() throws {
        let doc = try tokens()
        XCTAssertEqual(doc.motion.latencyBudgets.listNavigationP95Ms, 50)
        XCTAssertEqual(doc.motion.latencyBudgets.actionP95Ms, 100)
        XCTAssertEqual(BraidMotion.listNavigationBudgetMs, 50)
        XCTAssertEqual(BraidMotion.actionBudgetMs, 100)
        XCTAssertEqual(
            CockpitInteractionKind.listNavigation.budgetMs, 50,
            "the harness judges list navigation against the A1 50 ms"
        )
        XCTAssertEqual(CockpitInteractionKind.action.budgetMs, 100)
    }

    /// T1: the toast auto-dismiss interval rides the token.
    func testToastDismissIntervalRidesTheToken() throws {
        let doc = try tokens()
        XCTAssertEqual(
            BraidMotion.toastDismissAfter,
            TimeInterval(doc.motion.toastDismissAfterMs) / 1000.0
        )
    }
}
