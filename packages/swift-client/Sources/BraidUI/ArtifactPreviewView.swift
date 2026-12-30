// `ArtifactPreviewView.swift` — the SwiftUI rendering of the artifact
// preview outlines (M100 T2, `docs/milestones/M100.md`). The Quick Look
// extension (`apps/ContextBraid/ArtifactQL`) hosts this view in an
// `NSHostingView`; the outlines are the pure model in
// `ArtifactPreview.swift`. The label vocabulary mirrors the daemon's
// plain-English inspection findings (the same convention the M134
// report notes use — the content itself is the artifact's data, never
// instructions, INV-11).

import SwiftUI

/// The view model the extension builds from one file's outline.
public struct ArtifactPreviewModel: Equatable, Sendable {
    public let name: String
    public let outline: ArtifactPreview.Outline

    public init(name: String, outline: ArtifactPreview.Outline) {
        self.name = name
        self.outline = outline
    }
}

/// The preview rows (label + value pairs) one outline renders.
public enum ArtifactPreviewRows {
    /// The bounded rows for one outline — the extension's whole render.
    public static func rows(for model: ArtifactPreviewModel) -> [Row] {
        var rows: [Row] = []
        rows.append(Row(label: "File", value: model.name))
        switch model.outline {
        case let .archive(zip):
            rows.append(Row(label: "Type", value: zip.isContextPack ? "Context pack" : "Archive"))
            rows.append(Row(
                label: "Entries",
                value: "\(zip.entries.count) of \(zip.claimedEntries)"
            ))
            rows.append(Row(label: "Safety", value: zip.safety.verdict))
            for finding in zip.safety.findings.prefix(12) {
                let entry = finding.entry ?? "-"
                rows.append(Row(
                    label: "\(finding.severity): \(finding.code)",
                    value: "\(entry) — \(finding.detail)"
                ))
            }
            if zip.safety.truncated {
                rows.append(Row(label: "Note", value: "The walk hit the entry or byte cap; findings may be incomplete."))
            }
            for entry in zip.entries.prefix(64) {
                let size = entry.isDirectory ? "-" : Self.format(entry.uncompressedSize)
                rows.append(Row(label: entry.isDirectory ? "dir" : "file", value: "\(entry.name)  \(size)"))
            }
        case let .patch(outline):
            rows.append(Row(label: "Type", value: "Patch (unified diff)"))
            for file in outline.files.prefix(64) {
                let mark = file.isBinary ? "binary" : "+\(file.added) -\(file.deleted)"
                rows.append(Row(label: "file", value: "\(file.path)  \(mark)"))
            }
            if outline.truncated {
                rows.append(Row(label: "Note", value: "The file list is capped."))
            }
        case let .contextPack(pack):
            rows.append(Row(label: "Type", value: "Context pack"))
            rows.append(Row(label: "Repo", value: pack.repo))
            rows.append(Row(
                label: "Budget",
                value: pack.budgetTokens.map { "\(pack.estimatedTokens) of \($0) tokens" } ?? "\(pack.estimatedTokens) tokens"
            ))
            rows.append(Row(label: "Included", value: "\(pack.included.count)"))
            for path in pack.included.prefix(64) {
                rows.append(Row(label: "file", value: path.path))
            }
            for path in pack.excluded.prefix(24) {
                let detail = path.detail ?? "excluded"
                rows.append(Row(label: "excluded", value: "\(path.path)  \(detail)"))
            }
            if pack.truncated {
                rows.append(Row(label: "Note", value: "The pack was truncated by its budget; the manifest says so honestly."))
            }
        case let .unsupported(reason):
            rows.append(Row(label: "Type", value: "Unsupported"))
            rows.append(Row(label: "Note", value: reason))
        }
        return rows
    }

    public struct Row: Equatable, Identifiable, Sendable {
        public let label: String
        public let value: String
        public var id: String { "\(label)|\(value)" }
        public init(label: String, value: String) {
            self.label = label
            self.value = value
        }
    }

    /// Human bytes ("1.2 MB") without Foundation formatters the appex
    /// would need to localize.
    static func format(_ bytes: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .file)
    }
}

/// The Quick Look preview surface.
public struct ArtifactPreviewView: View {
    let model: ArtifactPreviewModel

    public init(model: ArtifactPreviewModel) {
        self.model = model
    }

    public var body: some View {
        let rows = ArtifactPreviewRows.rows(for: model)
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 4) {
                ForEach(ArtifactPreviewRows.rows(for: model)) { row in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(row.label)
                            .font(.system(.caption, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .frame(width: 110, alignment: .leading)
                            .textSelection(.enabled)
                        Text(row.value)
                            .font(.system(.caption, design: .monospaced))
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .textSelection(.enabled)
                    }
                }
            }
            .padding(16)
        }
        .frame(minWidth: 420, minHeight: 320)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Artifact preview: \(model.name), \(rows.first?.value ?? "")")
    }
}
