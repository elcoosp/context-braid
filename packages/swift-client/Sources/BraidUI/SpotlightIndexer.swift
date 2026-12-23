// `SpotlightIndexer.swift` — the Spotlight donation engine (M100 T1/T3,
// `docs/milestones/M100.md`: "CoreSpotlight donations with privacy
// controls (titles/metadata only, opt-in), deletion on removal" and
// "Respect \"do not index\" setting").
//
// The seam mirrors the M91 `LoginItemService` discipline: the production
// indexer calls the real `CSSearchableIndex` (compiled by the
// `swift-client` CI leg on macOS), tests substitute a deterministic fake
// through the [`SpotlightIndexing`] protocol (M2/M24 discipline — no
// system dialogs in CI). The sync engine itself is pure bookkeeping over
// one diff: donate what the daemon added, re-donate what changed, delete
// what the daemon removed, and on the disable path delete everything
// once (A2: "Disabling indexing removes all donated items"; INV-14:
// idempotent, exactly-once — a no-op state never re-donates).
//
// Privacy pins (INV-08/INV-11, PRIVACY.md's Spotlight entry):
// - donations carry titles and metadata only (names, branch, status,
//   kind, the repository path) — never conversation content, never
//   artifact bytes, and no `contentURL` for artifact blobs;
// - the gate is daemon-owned (`privacy.spotlight_indexing`, M100 T3) —
//   the engine donates nothing while it is off and removes every
//   donated item on the disable path.

import BraidClient
import CoreSpotlight
import Foundation
import UniformTypeIdentifiers

/// One item the engine donates to the system Spotlight index: stable
/// identity, domain, and title/metadata fields only.
public struct SpotlightDonation: Equatable, Sendable {
    /// The stable `uniqueIdentifier` — derived from the daemon's own ids
    /// (repo path, session id, artifact id), never a local counter.
    public let id: String
    /// The `domainIdentifier` tail (`repos` / `sessions` / `artifacts`);
    /// deletion by domain rides the same vocabulary.
    public let domain: String
    /// The display title (repository name, session title, artifact name).
    public let title: String
    /// The bounded metadata line (branch, agent+status, artifact kind).
    public let subtitle: String?
    /// Bounded search keywords (name parts and kind).
    public let keywords: [String]
    /// The repository path for repo donations — metadata that lets the
    /// user act on the hit; artifact/session donations stay path-free
    /// (no untrusted content or blob URL is ever donated).
    public let path: String?

    public init(
        id: String, domain: String, title: String, subtitle: String?,
        keywords: [String], path: String?
    ) {
        self.id = id
        self.domain = domain
        self.title = title
        self.subtitle = subtitle
        self.keywords = keywords
        self.path = path
    }
}

/// The system-index seam — the production instance wraps
/// `CSSearchableIndex.defaultIndex()`; tests substitute a recording fake.
public protocol SpotlightIndexing: Sendable {
    /// Donates (upserts) the given items (CSSearchableIndex.indexSearchableItems).
    func index(_ items: [SpotlightDonation]) async throws
    /// Deletes the named uniqueIdentifiers
    /// (CSSearchableIndex.deleteSearchableItems(withIdentifiers:)).
    func delete(ids: [String]) async throws
    /// Deletes every item the app donated
    /// (CSSearchableIndex.deleteAllSearchableItems).
    func deleteAll() async throws
}

/// The production indexer over the real `CoreSpotlight` index (macOS 14
/// floor, ADR 0020 §3). Never driven in tests — the CI macOS leg compiles
/// it and the app links it.
public struct CoreSpotlightIndexer: SpotlightIndexing {
    /// The domain prefix every donation carries, so `deleteAll` and the
    /// domain vocabulary are unambiguous.
    public static let domainPrefix = "com.contextbraid.app"

    private let index: CSSearchableIndex

    public init(index: CSSearchableIndex = .defaultIndex()) {
        self.index = index
    }

    public func index(_ items: [SpotlightDonation]) async throws {
        let searchable = items.map(Self.searchableItem)
        try await index.indexSearchableItems(searchable)
    }

    public func delete(ids: [String]) async throws {
        try await index.deleteSearchableItems(withIdentifiers: ids)
    }

    public func deleteAll() async throws {
        try await index.deleteAllSearchableItems()
    }

    /// Builds the real `CSSearchableItem`: titles and metadata only — the
    /// attribute set never receives conversation content, artifact bytes
    /// or a blob URL (the PRIVACY.md pin).
    public static func searchableItem(_ donation: SpotlightDonation) -> CSSearchableItem {
        let attributes = CSSearchableItemAttributeSet(contentType: .item)
        attributes.title = donation.title
        if let subtitle = donation.subtitle {
            attributes.contentDescription = subtitle
        }
        if !donation.keywords.isEmpty {
            attributes.keywords = donation.keywords
        }
        // The repository path is the one file-system field a repo
        // donation carries; the system renders it as the hit's detail.
        if let path = donation.path {
            attributes.contentURL = URL(fileURLWithPath: path)
        }
        return CSSearchableItem(
            uniqueIdentifier: donation.id,
            domainIdentifier: "\(Self.domainPrefix).\(donation.domain)",
            attributeSet: attributes
        )
    }
}

/// What one sync decided to do (the honest answer tests and the app log
/// read; empty = the no-op INV-14 state).
public struct SpotlightSyncReport: Equatable, Sendable {
    /// Items donated or upserted this sync.
    public let donated: [String]
    /// UniqueIdentifiers deleted this sync.
    public let removed: [String]
    /// Whether this sync wiped the whole index (the disable path, A2).
    public let wipedAll: Bool
    /// Whether the sync performed any index operation at all.
    public var isNoOp: Bool { donated.isEmpty && removed.isEmpty && !wipedAll }

    public init(donated: [String], removed: [String], wipedAll: Bool) {
        self.donated = donated
        self.removed = removed
        self.wipedAll = wipedAll
    }
}

/// The donation model → index operations bookkeeping (pure; public so
/// tests pin the decisions the engine serves).
public enum SpotlightSync {
    /// The id the engine donates a repository under (stable across
    /// restarts; derived from the daemon's own repo path).
    public static func repoId(path: String) -> String { "repo|\(path)" }

    /// The id for one artifact (the daemon's generated `art-…` id).
    public static func artifactId(_ id: String) -> String { "artifact|\(id)" }

    /// The donations the current dashboard + artifact list imply. Titles
    /// and metadata only (see the header pins); a repo carries its path,
    /// sessions and artifacts carry none.
    public static func desired(
        dashboard: DashboardPayload, artifacts: [ArtifactSummary]
    ) -> [SpotlightDonation] {
        var donations: [SpotlightDonation] = []
        for project in dashboard.projects {
            var keywords = [project.repo_name]
            if let branch = project.git_branch, !branch.isEmpty {
                keywords.append(branch)
            }
            donations.append(SpotlightDonation(
                id: repoId(path: project.repo_path),
                domain: "repos",
                title: project.repo_name,
                subtitle: project.git_branch,
                keywords: keywords,
                path: project.repo_path
            ))
        }
        for session in dashboard.sessions ?? [] {
            guard !session.archived else { continue }
            donations.append(SpotlightDonation(
                id: "session|\(session.id)",
                domain: "sessions",
                title: session.title ?? session.conversation_id,
                subtitle: "\(session.agent_id) · \(session.status.rawValue)",
                keywords: [session.agent_id, session.kind.rawValue],
                path: nil
            ))
        }
        for artifact in artifacts {
            donations.append(SpotlightDonation(
                id: artifactId(artifact.id),
                domain: "artifacts",
                title: artifact.name,
                subtitle: artifact.kind,
                keywords: [artifact.kind ?? "artifact"],
                path: nil
            ))
        }
        return donations
    }

    /// The diff against the live ids: upsert anything whose donation
    /// changed, delete anything that vanished. Sorted, so the report is
    /// stable and the INV-14 no-op is exact (same input → same report).
    public static func plan(
        desired: [SpotlightDonation], live: [String: SpotlightDonation]
    ) -> SpotlightSyncReport {
        let desiredById = Dictionary(uniqueKeysWithValues: desired.map { ($0.id, $0) })
        var donated: [String] = []
        for (id, donation) in desiredById.sorted(by: { $0.key < $1.key }) {
            if live[id] != donation {
                donated.append(id)
            }
        }
        let removed = live.keys.filter { desiredById[$0] == nil }.sorted()
        return SpotlightSyncReport(
            donated: donated,
            removed: removed,
            wipedAll: false
        )
    }
}

/// The Spotlight engine (M100 T1): owns the diff state and drives the
/// real/fake index through one entry point. An actor so the app's feed
/// task and the settings pane cannot interleave two plans.
public actor SpotlightIndexer {
    private let index: any SpotlightIndexing
    /// The donations the index is believed to hold, by id — the diff's
    /// left side, reset honestly on wipe.
    private var live: [String: SpotlightDonation] = [:]

    public init(index: any SpotlightIndexing) {
        self.index = index
    }

    /// One full sync (T1 diff + T3 gate). Throws when the system index
    /// refuses — the caller surfaces the error, the local diff state
    /// stays untouched (no phantom deletions).
    public func sync(
        dashboard: DashboardPayload, artifacts: [ArtifactSummary], enabled: Bool
    ) async throws -> SpotlightSyncReport {
        guard enabled else {
            // A2: disabling removes all donated items. Wipe exactly once
            // — the next disable-sync with an empty diff is a no-op
            // (INV-14: no repeated deleteAll storms against the system).
            guard !live.isEmpty else {
                return SpotlightSyncReport(donated: [], removed: [], wipedAll: false)
            }
            try await index.deleteAll()
            live = [:]
            return SpotlightSyncReport(donated: [], removed: [], wipedAll: true)
        }
        let donations = SpotlightSync.desired(dashboard: dashboard, artifacts: artifacts)
        let desiredById = Dictionary(uniqueKeysWithValues: donations.map { ($0.id, $0) })
        let report = SpotlightSync.plan(desired: donations, live: live)
        if !report.donated.isEmpty {
            try await index.index(report.donated.compactMap { desiredById[$0] })
        }
        if !report.removed.isEmpty {
            try await index.delete(ids: report.removed)
        }
        var updated = live
        for id in report.donated {
            if let donation = desiredById[id] {
                updated[id] = donation
            }
        }
        for id in report.removed {
            updated.removeValue(forKey: id)
        }
        live = updated
        return report
    }
}
