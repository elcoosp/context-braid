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
            kind: kind,
            size: size,
            name: name,
            sha256: String(repeating: "a", count: 64),
            session: "sess-1",
            platform: "zai",
            url: nil,
            repo: repo,
            worktree: nil,
            createdAtMs: 1_760_000_000_000,
            state: state,
            safetyVerdict: verdict,
            safetyNotes: ""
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

    func testPreviewMarkdownShapesTheTreePageHonestly() {
        let markdown = ArtifactInboxViewModel.previewMarkdown(ArtifactPreviewResult(
            artifactId: "art-1", previewKind: "tree",
            entries: [
                ArtifactPreviewEntry(name: "src/main.rs", size: 12, isDir: false),
                ArtifactPreviewEntry(name: "assets/", size: 0, isDir: true),
            ],
            totalEntries: 5200, entriesTruncated: true,
            text: nil, textTruncated: false
        ))
        XCTAssertTrue(markdown.contains("Showing the first 2 of 5,200 entries"), markdown)
    }

    @MainActor
    func testStartLoadsThePageAndDrivesTheDefaultPreview() async throws {
        let fake = ArtifactInboxClientFake()
        fake.previewAnswer = ArtifactPreviewResult(
            artifactId: "art-1", previewKind: "tree",
            entries: [ArtifactPreviewEntry(name: "a.txt", size: 1, isDir: false)],
            totalEntries: 1, entriesTruncated: false, text: nil, textTruncated: false
        )
        let model = ArtifactInboxViewModel(client: fake, listPage: { [makeSummary()] })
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
        let model = ArtifactInboxViewModel(client: fake, listPage: { [makeSummary()] })
        await model.start()
        let path = await model.copyPath()
        XCTAssertNil(path, "the fake answers the honest null")
        XCTAssertEqual(model.state.lastActionReport, "missing")
    }
}
