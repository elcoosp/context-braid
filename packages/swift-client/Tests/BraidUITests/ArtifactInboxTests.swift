// ArtifactInboxTests.swift — the M139 inbox acceptance pins (macOS CI leg;
// `swift test --package-path packages/swift-client`): the decision core's
// filters/badges (T1) and the actions over the scripted client (T2), with
// A1's honest preview states.

import BraidClient
import BraidUI
import XCTest

@testable import BraidUI

final class ArtifactInboxTests: XCTestCase {
    func makeSummary(
        id: String = "art-1",
        name: String = "my-repo--build.zip",
        kind: String = "archive",
        state: String = "inspected",
        verdict: String? = "clean",
        size: UInt64 = 1536,
        repo: String? = "/work/my-repo"
    ) -> ArtifactSummary {
        ArtifactSummary(
            id: id,
            name: name,
            kind: kind,
            repoPath: repo,
            state: state,
            verdict: verdict,
            createdAtMs: 1_760_000_000_000
        )
    }

    func testRepoLabelMirrorsTheCaptureNameInference() {
        XCTAssertEqual(ArtifactInboxState.repoLabel(of: makeSummary()), "my-repo")
        XCTAssertEqual(ArtifactInboxState.repoLabel(of: makeSummary(name: "plain.zip")), "drop")
    }

    func testFiltersNarrowByKindStateAndQuery() {
        let rows = [
            ArtifactInboxState.row(for: makeSummary()),
            ArtifactInboxState.row(for: makeSummary(
                id: "art-2", name: "other-repo--fix.patch",
                kind: "patch", state: "applied", repo: "/work/other-repo"
            )),
        ]
        let patchOnly = ArtifactInboxState.filter(
            rows: rows, filter: ArtifactInboxFilter(kind: .patch)
        )
        XCTAssertEqual(patchOnly.count, 1)
        let appliedOnly = ArtifactInboxState.filter(
            rows: rows, filter: ArtifactInboxFilter(state: .applied)
        )
        XCTAssertEqual(appliedOnly.count, 1)
        let searched = ArtifactInboxState.filter(
            rows: rows, filter: ArtifactInboxFilter(query: "MY-REPO")
        )
        XCTAssertEqual(searched.count, 1)
    }

    func testSafetyBadgeMapsTheM134VocabularyHonestly() {
        XCTAssertEqual(ArtifactSafetyBadge(verdict: "clean"), .safe)
        XCTAssertEqual(ArtifactSafetyBadge(verdict: "suspicious"), .review)
        XCTAssertEqual(ArtifactSafetyBadge(verdict: "blocked"), .blocked)
        XCTAssertEqual(ArtifactSafetyBadge(verdict: "pending"), .uninspected)
        XCTAssertEqual(ArtifactSafetyBadge(verdict: nil), .uninspected)
    }

    @MainActor
    func testPreviewMarkdownShapesTheTreePageHonestly() {
        let markdown = ArtifactInboxViewModel.previewMarkdown(ArtifactPreviewResult(
            artifact_id: "art-1",
            entries: [
                ArtifactPreviewEntry(is_dir: false, name: "src/main.rs", size: 12),
                ArtifactPreviewEntry(is_dir: true, name: "assets/", size: 0),
            ],
            entries_truncated: true,
            preview_kind: "tree",
            text: nil,
            text_truncated: false,
            total_entries: 5200
        ))
        XCTAssertTrue(markdown.contains("Showing the first 2 of 5200 entries"), markdown)
    }

    @MainActor
    func testStartLoadsThePageAndDrivesTheDefaultPreview() async throws {
        let fake = ArtifactInboxClientFake()
        fake.previewAnswer = ArtifactPreviewResult(
            artifact_id: "art-1",
            entries: [ArtifactPreviewEntry(is_dir: false, name: "a.txt", size: 1)],
            entries_truncated: false,
            preview_kind: "tree",
            text: nil,
            text_truncated: false,
            total_entries: 1
        )
        let model = ArtifactInboxViewModel(client: fake, listPage: { [self.makeSummary()] })
        await model.start()
        XCTAssertEqual(model.state.rows.count, 1)
        XCTAssertEqual(model.state.selectedId, "art-1")
        if case .loaded(let kind, let markdown, _) = model.state.preview {
            XCTAssertEqual(kind, "tree")
            XCTAssertTrue(markdown.contains("a.txt"))
        } else {
            XCTFail("the default selection drives the bounded preview")
        }
        XCTAssertEqual(fake.history, ["artifact.preview"])
    }

    @MainActor
    func testCopyPathSurfacesTheHonestMissingAnswer() async throws {
        let fake = ArtifactInboxClientFake()
        let model = ArtifactInboxViewModel(client: fake, listPage: { [self.makeSummary()] })
        await model.start()
        let path = await model.copyPath()
        XCTAssertNil(path, "the fake answers the honest null")
        XCTAssertEqual(model.state.lastActionReport, "missing")
    }
}
