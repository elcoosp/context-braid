// `SpotlightIndexerTests.swift` — the M100 T1/T3 donation engine
// (`docs/milestones/M100.md`). Pinned here, quoting the plan:
// > **T1.** CoreSpotlight donations with privacy controls (titles/metadata
// > only, opt-in), deletion on removal.
// > **A1.** Searching a repo or artifact name in Spotlight shows
// > ContextBraid results when enabled.
// > **A2.** Disabling indexing removes all donated items.
//
// The engine drives a recording fake through the `SpotlightIndexing`
// seam (the M91 discipline — the production `CoreSpotlightIndexer` calls
// the real `CSSearchableIndex` and is compiled by the CI macOS leg), so
// every decision here is deterministic: the diff donates upserts,
// deletes what vanished, never re-donates unchanged state (INV-14) and
// wipes exactly once on the disable path.

import BraidClient
import XCTest

@testable import BraidUI

/// The recording fake the engine drives (deterministic, M24 rule).
private final class RecordingIndex: SpotlightIndexing, @unchecked Sendable {
    private let lock = NSLock()
    private(set) var indexed: [[SpotlightDonation]] = []
    private(set) var deletedIds: [[String]] = []
    private(set) var deleteAllCount = 0
    private(set) var callOrder: [String] = []

    func index(_ items: [SpotlightDonation]) async throws {
        lock.lock()
        indexed.append(items)
        callOrder.append("index:\(items.count)")
        lock.unlock()
    }

    func delete(ids: [String]) async throws {
        lock.lock()
        deletedIds.append(ids)
        callOrder.append("delete:\(ids.count)")
        lock.unlock()
    }

    func deleteAll() async throws {
        lock.lock()
        deleteAllCount += 1
        callOrder.append("deleteAll")
        lock.unlock()
    }

    /// All donations ever indexed, by id (the fake's stand-in for the
    /// system index contents).
    var live: [String: SpotlightDonation] {
        lock.lock()
        defer { lock.unlock() }
        var map: [String: SpotlightDonation] = [:]
        for batch in indexed {
            for donation in batch {
                map[donation.id] = donation
            }
        }
        for batch in deletedIds {
            for id in batch {
                map.removeValue(forKey: id)
            }
        }
        return map
    }
}

final class SpotlightIndexerTests: XCTestCase {
    private func workspace(
        name: String, branch: String? = "main"
    ) -> ProjectWorkspace {
        ProjectWorkspace(
            repo_name: name,
            repo_path: "/Users/dev/Repos/\(name)",
            tabs: [],
            has_alert: false,
            git_branch: branch
        )
    }

    private func artifact(
        id: String, name: String, kind: String? = "archive"
    ) -> ArtifactSummary {
        ArtifactSummary(id: id, name: name, kind: kind)
    }

    private func dashboard(_ projects: [ProjectWorkspace]) -> DashboardPayload {
        DashboardPayload(projects: projects, sessions: nil)
    }

    // MARK: T1 — the donation model

    /// Repos donate under the path-derived stable id with title/branch/
    /// path metadata (A1's "repo name in Spotlight" shape).
    func testDonationsMapReposWithStableIdsAndMetadata() {
        let donations = SpotlightSync.desired(
            dashboard: dashboard([workspace(name: "braid", branch: "feat/x")]),
            artifacts: []
        )
        XCTAssertEqual(donations.count, 1)
        let donation = donations[0]
        XCTAssertEqual(donation.id, "repo|/Users/dev/Repos/braid")
        XCTAssertEqual(donation.domain, "repos")
        XCTAssertEqual(donation.title, "braid")
        XCTAssertEqual(donation.subtitle, "feat/x")
        XCTAssertEqual(donation.path, "/Users/dev/Repos/braid")
        XCTAssertTrue(donation.keywords.contains("braid"))
        XCTAssertTrue(donation.keywords.contains("feat/x"))
    }

    /// Artifacts donate under the daemon's id with the kind as metadata
    /// (A1's "artifact name in Spotlight" shape).
    func testDonationsMapArtifactsUnderTheDaemonId() {
        let donations = SpotlightSync.desired(
            dashboard: dashboard([]),
            artifacts: [artifact(id: "art-abc123-fix", name: "fix-ui.zip")]
        )
        XCTAssertEqual(donations.count, 1)
        XCTAssertEqual(donations[0].id, "artifact|art-abc123-fix")
        XCTAssertEqual(donations[0].domain, "artifacts")
        XCTAssertEqual(donations[0].title, "fix-ui.zip")
        XCTAssertEqual(donations[0].subtitle, "archive")
        XCTAssertNil(donations[0].path, "no blob or path is donated for an artifact")
    }

    /// Archived sessions never donate (the honest lifecycle, INV-15).
    func testArchivedSessionsAreNotDonated() {
        let session = SessionSummary(
            agent_id: "brave", archived: true, artifact_count: 0,
            conversation_id: "c1", id: "web:brave|default|c1", kind: .web,
            last_activity_ms: 0, profile: nil, repo: nil, started_at_ms: 0,
            status: .archived, title: "done", turn_count: 1
        )
        let donations = SpotlightSync.desired(
            dashboard: DashboardPayload(projects: [], sessions: [session]),
            artifacts: []
        )
        XCTAssertTrue(donations.isEmpty)
    }

    /// The privacy pin: repo donations carry the path; session and
    /// artifact donations carry no file-system field at all.
    func testOnlyRepoDonationsCarryAPath() {
        let session = SessionSummary(
            agent_id: "brave", archived: false, artifact_count: 0,
            conversation_id: "c1", id: "web:brave|default|c1", kind: .web,
            last_activity_ms: 0, profile: nil, repo: nil, started_at_ms: 0,
            status: .live, title: "Refactor the parser", turn_count: 2
        )
        let donations = SpotlightSync.desired(
            dashboard: DashboardPayload(
                projects: [workspace(name: "braid")], sessions: [session]
            ),
            artifacts: [artifact(id: "art-1", name: "turn-1.patch", kind: "patch")]
        )
        let paths = donations.filter { $0.path != nil }
        XCTAssertEqual(paths.count, 1)
        XCTAssertEqual(paths[0].domain, "repos")
    }

    // MARK: T1 — the diff engine

    /// The first sync donates everything; an identical second sync is
    /// the exact no-op (INV-14: unchanged state produces no operations).
    func testSyncDonatesOnceAndThenIsANoOp() async throws {
        let index = RecordingIndex()
        let engine = SpotlightIndexer(index: index)
        let payload = dashboard([workspace(name: "braid")])

        let first = try await engine.sync(
            dashboard: payload, artifacts: [], enabled: true
        )
        XCTAssertEqual(first.donated, ["repo|/Users/dev/Repos/braid"])
        XCTAssertTrue(first.removed.isEmpty)
        XCTAssertFalse(first.wipedAll)

        let second = try await engine.sync(
            dashboard: payload, artifacts: [], enabled: true
        )
        XCTAssertTrue(second.isNoOp, "unchanged state never re-donates (INV-14)")
        XCTAssertEqual(index.callOrder.count, 1)
    }

    /// A removed repository is deleted from the index ("deletion on
    /// removal"); a changed branch is re-donated as an upsert.
    func testSyncDeletesRemovedAndUpsertsChanged() async throws {
        let index = RecordingIndex()
        let engine = SpotlightIndexer(index: index)
        _ = try await engine.sync(
            dashboard: dashboard([workspace(name: "braid"), workspace(name: "web")]),
            artifacts: [], enabled: true
        )

        // `web` vanished; `braid` changed branch.
        let report = try await engine.sync(
            dashboard: dashboard([
                workspace(name: "braid", branch: "feat/next")
            ]),
            artifacts: [], enabled: true
        )
        XCTAssertEqual(report.removed, ["repo|/Users/dev/Repos/web"])
        XCTAssertEqual(report.donated, ["repo|/Users/dev/Repos/braid"])
        XCTAssertEqual(index.live["repo|/Users/dev/Repos/web"], nil)
        XCTAssertEqual(index.live["repo|/Users/dev/Repos/braid"]?.subtitle, "feat/next")
    }

    // MARK: T3 / A2 — the gate

    /// A2: disabling wipes every donated item, exactly once.
    func testDisableWipesAllDonationsExactlyOnce() async throws {
        let index = RecordingIndex()
        let engine = SpotlightIndexer(index: index)
        _ = try await engine.sync(
            dashboard: dashboard([workspace(name: "braid")]),
            artifacts: [artifact(id: "art-1", name: "turn-1.patch", kind: "patch")],
            enabled: true
        )
        XCTAssertEqual(index.live.count, 2)

        let wipe = try await engine.sync(dashboard: dashboard([]), artifacts: [], enabled: false)
        XCTAssertTrue(wipe.wipedAll)
        XCTAssertTrue(index.live.isEmpty, "the fake index holds nothing after the wipe")
        XCTAssertEqual(index.deleteAllCount, 1)

        // The gate stays off: repeated syncs never re-donate and never
        // re-wipe (INV-14: the disable path is exactly-once).
        let again = try await engine.sync(dashboard: dashboard([]), artifacts: [], enabled: false)
        XCTAssertTrue(again.isNoOp)
        let still = try await engine.sync(
            dashboard: dashboard([workspace(name: "braid")]), artifacts: [], enabled: false
        )
        XCTAssertTrue(still.isNoOp, "the gate donates nothing while disabled")
        XCTAssertEqual(index.deleteAllCount, 1)
        XCTAssertTrue(index.live.isEmpty)
    }

    /// Re-enabling re-donates the current state as a fresh first sync.
    func testReenableRedonatesTheCurrentState() async throws {
        let index = RecordingIndex()
        let engine = SpotlightIndexer(index: index)
        _ = try await engine.sync(dashboard: dashboard([]), artifacts: [], enabled: false)
        _ = try await engine.sync(
            dashboard: dashboard([workspace(name: "braid")]), artifacts: [], enabled: false
        )
        XCTAssertTrue(index.live.isEmpty)

        let report = try await engine.sync(
            dashboard: dashboard([workspace(name: "braid")]), artifacts: [], enabled: true
        )
        XCTAssertEqual(report.donated, ["repo|/Users/dev/Repos/braid"])
        XCTAssertEqual(index.live.count, 1)
    }

    // MARK: T2 — the real CoreSpotlight mapping

    /// The production mapping builds a searchable item with the domain
    /// prefix and title/metadata only — no conversation content, no blob
    /// URL (the PRIVACY.md pin).
    func testCoreSpotlightMappingCarriesTitlesAndMetadataOnly() {
        let donation = SpotlightDonation(
            id: "repo|/Users/dev/Repos/braid",
            domain: "repos",
            title: "braid",
            subtitle: "feat/x",
            keywords: ["braid", "feat/x"],
            path: "/Users/dev/Repos/braid"
        )
        let item = CoreSpotlightIndexer.searchableItem(donation)
        XCTAssertEqual(item.uniqueIdentifier, "repo|/Users/dev/Repos/braid")
        XCTAssertEqual(item.domainIdentifier, "com.contextbraid.app.repos")
        XCTAssertEqual(item.attributeSet.title, "braid")
        XCTAssertEqual(item.attributeSet.contentDescription, "feat/x")
        XCTAssertEqual(item.attributeSet.keywords, ["braid", "feat/x"])
        XCTAssertEqual(item.attributeSet.contentURL?.path, "/Users/dev/Repos/braid")
        // The privacy pin: the attribute set never gains conversation
        // text — the text-content field stays nil for every donation.
        XCTAssertNil(item.attributeSet.textContent)
    }

    /// A donation without a path maps to no content URL at all (artifact
    /// and session donations stay blob-free).
    func testCoreSpotlightMappingOmitsTheURLForPathFreeDonations() {
        let donation = SpotlightDonation(
            id: "artifact|art-1", domain: "artifacts",
            title: "turn-1.patch", subtitle: "patch", keywords: ["patch"], path: nil
        )
        let item = CoreSpotlightIndexer.searchableItem(donation)
        XCTAssertNil(item.attributeSet.contentURL)
        XCTAssertEqual(item.domainIdentifier, "com.contextbraid.app.artifacts")
    }
}
