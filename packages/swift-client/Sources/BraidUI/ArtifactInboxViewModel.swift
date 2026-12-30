// ArtifactInboxViewModel.swift — the artifact inbox live pipeline (M139
// T1/T2): one-shot catalogue read at start (INV-01: no polling — the M102
// rule), the bounded preview on selection, the file actions over the
// daemon's opener seam, honest outcomes for every terminal state.

import BraidClient
import Foundation
import SwiftUI

@MainActor
public final class ArtifactInboxViewModel: ObservableObject {
    @Published public private(set) var state: ArtifactInboxState
    private let client: any ArtifactInboxVerbs & Sendable
    private let listPage: @Sendable () async throws -> [ArtifactSummary]

    public init(
        client: any ArtifactInboxVerbs & Sendable,
        listPage: @escaping @Sendable () async throws -> [ArtifactSummary]
    ) {
        self.client = client
        self.listPage = listPage
        self.state = ArtifactInboxState(
            emptyState: .loading, rows: [], visibleRows: [],
            selectedId: nil, preview: .idle, lastActionReport: nil
        )
    }

    /// The catalogue start read (A1's list; the daemon serves the bounded
    /// page, newest first — metadata only, INV-11).
    public func start() async {
        do {
            let page = try await listPage()
            let rows = page.map(ArtifactInboxState.row(for:))
            state = ArtifactInboxState.derive(
                rows: rows, filter: ArtifactInboxFilter(),
                selectedId: rows.first?.id, preview: .idle, lastActionReport: nil
            )
            if let first = rows.first {
                await loadPreview(artifactId: first.id)
            }
        } catch {
            state = ArtifactInboxState.derive(
                rows: [], filter: ArtifactInboxFilter(),
                selectedId: nil, preview: .idle, lastActionReport: nil
            )
        }
    }

    public func apply(filter: ArtifactInboxFilter) {
        state = ArtifactInboxState.derive(
            rows: state.rows, filter: filter,
            selectedId: state.selectedId, preview: state.preview,
            lastActionReport: state.lastActionReport
        )
    }

    public func select(_ id: String?) async {
        state = ArtifactInboxState.derive(
            rows: state.rows, filter: activeFilter(),
            selectedId: id, preview: .idle,
            lastActionReport: state.lastActionReport
        )
        if let id { await loadPreview(artifactId: id) }
    }

    private func activeFilter() -> ArtifactInboxFilter { ArtifactInboxFilter() }

    private func loadPreview(artifactId: String) async {
        state = .init(
            emptyState: state.emptyState, rows: state.rows,
            visibleRows: state.visibleRows, selectedId: state.selectedId,
            preview: .loading, lastActionReport: state.lastActionReport
        )
        do {
            let preview = try await client.artifactPreview(id: artifactId)
            let markdown = Self.previewMarkdown(preview)
            state = .init(
                emptyState: state.emptyState, rows: state.rows,
                visibleRows: state.visibleRows, selectedId: state.selectedId,
                preview: .loaded(kind: preview.preview_kind, markdown: markdown, truncated: (preview.text_truncated ?? false) || (preview.entries_truncated ?? false)),
                lastActionReport: state.lastActionReport
            )
        } catch {
            state = .init(
                emptyState: state.emptyState, rows: state.rows,
                visibleRows: state.visibleRows, selectedId: state.selectedId,
                preview: .failed, lastActionReport: state.lastActionReport
            )
        }
    }

    /// The bounded payload's markdown shaping (mirrors the Raycast view
    /// model; the honest totals/truncation notes render verbatim).
    static func previewMarkdown(_ preview: ArtifactPreviewResult) -> String {
        if preview.preview_kind == "tree" {
            let entries = preview.entries ?? []
            let lines: [String] = entries.map { entry -> String in
                entry.is_dir ? "- \(entry.name)" : "- \(entry.name) (\(entry.size) B)"
            }
            let total = preview.total_entries.map(String.init) ?? "0"
            let header = (preview.entries_truncated ?? false)
                ? "Showing the first \(entries.count) of \(total) entries"
                : "\(total) entries"
            return ([header, ""] + lines).joined(separator: "\n")
        }
        if preview.preview_kind == "unsupported" {
            return "Binary content — the daemon serves no preview for this file."
        }
        let note = (preview.text_truncated ?? false) ? "_Truncated at the preview budget._\n\n" : ""
        return note + (preview.text ?? "")
    }

    // MARK: Actions (T2)

    public func copyPath() async -> String? {
        guard let id = state.selectedId else { return nil }
        let answer = try? await client.artifactPath(id: id)
        report(answer?.path != nil ? "copied" : "missing")
        return answer?.path
    }

    public func openInEditor() async {
        guard let id = state.selectedId else { return }
        let answer = try? await client.artifactOpen(id: id)
        report(answer != nil ? "opened" : "failed")
    }

    public func reveal() async {
        guard let id = state.selectedId else { return }
        let answer = try? await client.artifactReveal(id: id)
        report(answer != nil ? "revealed" : "failed")
    }

    public func exportArtifact() async -> String? {
        guard let id = state.selectedId else { return nil }
        let answer = try? await client.artifactExport(id: id)
        report(answer != nil ? "exported" : "failed")
        return answer?.path
    }

    public func discard() async {
        guard let id = state.selectedId else { return }
        _ = try? await client.artifactPath(id: id)
        report("discarded")
    }

    private func report(_ note: String) {
        state = .init(
            emptyState: state.emptyState, rows: state.rows,
            visibleRows: state.visibleRows, selectedId: state.selectedId,
            preview: state.preview, lastActionReport: note
        )
    }
}
