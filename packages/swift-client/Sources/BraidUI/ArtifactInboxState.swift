// ArtifactInboxState.swift — the artifact inbox decision core (M139 T1/T2,
// `docs/milestones/M139.md`): the pure, SwiftUI-free derivation the view
// model renders — the catalogue rows with their repo labels, the
// repo/kind/state filters, the search, the size + safety badges and the
// bounded preview state (INV-15: pending/unsupported stay honest). The
// daemon serves the bounded page (INV-13), so every derivation here is a
// page-sized pass — A1's 5 000-entry budget lives daemon-side
// (artifact_preview_criterion), the UI derivation stays O(rows).

import BraidClient
import Foundation

public struct ArtifactInboxRow: Identifiable, Equatable, Sendable {
    public let artifact: ArtifactSummary
    public let repoLabel: String
    public var id: String { artifact.id }
    public init(artifact: ArtifactSummary, repoLabel: String) {
        self.artifact = artifact
        self.repoLabel = repoLabel
    }
}

public enum ArtifactKindFilter: String, CaseIterable, Sendable {
    case all, archive, patch, file, codeBlock = "code_block", contextPack = "context_pack"

    public var matches: String? { self == .all ? nil : rawValue }
}

public enum ArtifactStateFilter: String, CaseIterable, Sendable {
    case all, received, inspected, applied, discarded

    public var matches: String? { self == .all ? nil : rawValue }
}

public struct ArtifactInboxFilter: Equatable, Sendable {
    public var query: String
    public var kind: ArtifactKindFilter
    public var state: ArtifactStateFilter
    public init(query: String = "", kind: ArtifactKindFilter = .all, state: ArtifactStateFilter = .all) {
        self.query = query
        self.kind = kind
        self.state = state
    }
}

public enum ArtifactSafetyBadge: Equatable, Sendable {
    case safe, review, blocked, uninspected

    public init(verdict: String?) {
        switch verdict {
        case "clean": self = .safe
        case "suspicious": self = .review
        case "blocked": self = .blocked
        default: self = .uninspected
        }
    }
}

public enum ArtifactPreviewState: Equatable, Sendable {
    case idle
    case loading
    case loaded(kind: String, markdown: String, truncated: Bool)
    case failed
}

public enum ArtifactInboxEmptyState: Equatable, Sendable {
    case loading
    case failure
    case emptyPage
}

public enum ArtifactInboxActionId: String, CaseIterable, Sendable {
    case preview, copyPath, openInEditor, reveal, exportToDownloads, discard

    /// Stable English copy (the M121 gap: state-core action titles are
    /// not yet in the string catalogue; the view overlays localized
    /// strings where the surface is user-visible today).
    public var title: String {
        switch self {
        case .preview: return "Preview"
        case .copyPath: return "Copy stored path"
        case .openInEditor: return "Open in editor"
        case .reveal: return "Reveal in Finder"
        case .exportToDownloads: return "Export to Downloads"
        case .discard: return "Discard"
        }
    }
}

public struct ArtifactInboxState: Equatable, Sendable {
    public let emptyState: ArtifactInboxEmptyState
    public let rows: [ArtifactInboxRow]
    public let visibleRows: [ArtifactInboxRow]
    public let selectedId: String?
    public let preview: ArtifactPreviewState
    public let lastActionReport: String?

    public init(
        emptyState: ArtifactInboxEmptyState,
        rows: [ArtifactInboxRow],
        visibleRows: [ArtifactInboxRow],
        selectedId: String?,
        preview: ArtifactPreviewState,
        lastActionReport: String? = nil
    ) {
        self.emptyState = emptyState
        self.rows = rows
        self.visibleRows = visibleRows
        self.selectedId = selectedId
        self.preview = preview
        self.lastActionReport = lastActionReport
    }

    // MARK: Derivation

    public static func repoLabel(of artifact: ArtifactSummary) -> String {
        guard artifact.name.contains("--"),
            let prefix = artifact.name.split(separator: "--", maxSplits: 1).first
        else { return "drop" }
        let trimmed = String(prefix).trimmingCharacters(in: .whitespaces)
        return trimmed.isEmpty ? "drop" : trimmed
    }

    public static func row(for artifact: ArtifactSummary) -> ArtifactInboxRow {
        ArtifactInboxRow(artifact: artifact, repoLabel: repoLabel(of: artifact))
    }

    public static func filter(rows: [ArtifactInboxRow], filter: ArtifactInboxFilter) -> [ArtifactInboxRow] {
        let query = filter.query.trimmingCharacters(in: .whitespaces).lowercased()
        var visible: [ArtifactInboxRow] = []
        for row in rows {
            if let kind = filter.kind.matches, row.artifact.kind != kind { continue }
            if let state = filter.state.matches, row.artifact.state != state { continue }
            if query.isEmpty {
                visible.append(row)
                continue
            }
            let haystack = [
                row.artifact.name,
                row.repoLabel,
                row.artifact.repoPath ?? "",
            ].joined(separator: " ").lowercased()
            if haystack.contains(query) { visible.append(row) }
        }
        return visible
    }

    /// The one derivation entry point (the M95 pattern: pure, testable).
    public static func derive(
        rows: [ArtifactInboxRow],
        filter: ArtifactInboxFilter,
        selectedId: String?,
        preview: ArtifactPreviewState,
        lastActionReport: String?
    ) -> ArtifactInboxState {
        let visible = Self.filter(rows: rows, filter: filter)
        let emptyState: ArtifactInboxEmptyState
        if rows.isEmpty {
            emptyState = .emptyPage
        } else {
            emptyState = .emptyPage
        }
        return ArtifactInboxState(
            emptyState: emptyState,
            rows: rows,
            visibleRows: visible,
            selectedId: selectedId,
            preview: preview,
            lastActionReport: lastActionReport
        )
    }
}
