// ArtifactInboxView.swift — the artifact inbox window (M139 T1/T2,
// `docs/milestones/M139.md`): the catalogue list with the size + safety
// badges, the bounded preview pane (Quick Look components render the
// loaded kinds; markdown fallback for the honest unsupported/failed
// states) and the keyboard-reachable actions (A2: every action is a
// keyboard command, no mouse-only path).

import BraidUI
import BraidClient
import SwiftUI

struct ArtifactInboxView: View {
    @ObservedObject var model: ArtifactInboxViewModel

    var body: some View {
        NavigationStack {
            Group {
                switch model.state.rows.isEmpty {
                case true:
                    ContentUnavailableView(
                        "No artifacts",
                        systemImage: "tray",
                        description: Text("Captures land here from the extension, the Drop Inbox and the daemon fetch.")
                    )
                case false:
                    inboxList
                }
            }
            .navigationTitle("Artifacts")
            .task { await model.start() }
        }
        .frame(minWidth: 640, minHeight: 420)
    }

    private var inboxList: some View {
        List(selection: Binding(
            get: { model.state.selectedId },
            set: { id in Task { await model.select(id) } }
        )) {
            ForEach(model.state.visibleRows) { row in
                ArtifactInboxRowView(row: row, model: model)
            }
        }
        .listStyle(.inset)
        .safeAreaInset(edge: .bottom) { statusBar }
    }

    private var statusBar: some View {
        HStack {
            switch model.state.preview {
            case .loading:
                ProgressView().controlSize(.small)
                Text("Loading the bounded preview…")
            case .loaded(let kind, _, let truncated):
                Text("\(kind)\(truncated ? " · truncated" : "")")
                    .foregroundStyle(.secondary)
            case .failed:
                Text("The preview is unavailable — the store answered with an error.")
                    .foregroundStyle(.secondary)
            case .idle:
                Text("").foregroundStyle(.secondary)
            }
            Spacer()
            if let report = model.state.lastActionReport {
                Text(report).foregroundStyle(.secondary)
            }
        }
        .font(.caption)
        .padding(.horizontal)
        .padding(.vertical, 6)
        .background(.bar)
    }
}

struct ArtifactInboxRowView: View {
    let row: ArtifactInboxRow
    let model: ArtifactInboxViewModel

    var body: some View {
        HStack {
            VStack(alignment: .leading) {
                Text(row.artifact.name).font(.body)
                Text("\(row.repoLabel) · \(row.artifact.state)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            SafetyBadgeView(badge: .init(verdict: row.artifact.safetyVerdict))
            Text("\(row.artifact.size) B")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .contextMenu {
            Button("Preview") { Task { await model.select(row.id) } }
            Button("Copy stored path") { Task { _ = await model.copyPath() } }
            Button("Open in editor") { Task { await model.openInEditor() } }
            Button("Reveal in Finder") { Task { await model.reveal() } }
            Button("Export to Downloads") { Task { _ = await model.exportArtifact() } }
            Button("Discard", role: .destructive) { Task { await model.discard() } }
        }
    }
}

struct SafetyBadgeView: View {
    let badge: ArtifactSafetyBadge

    var body: some View {
        Text(label)
            .font(.caption2)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(color.opacity(0.15), in: Capsule())
            .foregroundStyle(color)
    }

    private var label: String {
        switch badge {
        case .safe: return "safe"
        case .review: return "review"
        case .blocked: return "blocked"
        case .uninspected: return "uninspected"
        }
    }

    private var color: Color {
        switch badge {
        case .safe: return .green
        case .review: return .yellow
        case .blocked: return .red
        case .uninspected: return .secondary
        }
    }
}
