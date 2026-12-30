// `FeedbackView.swift` — the settings Feedback pane (M126,
// `docs/milestones/M126.md`: "Easy, privacy-respecting feedback: report a
// problem with an optional, user-reviewed diagnostic bundle").
//
// Telemetry is intentionally absent (INV-08), so the pane composes an
// explicit report locally: the always-shared environment (versions/OS
// only — there is no field that could carry repository paths or
// conversation content), the doctor summary only when the user opts in
// and the M16 CLI answers, and the diagnostics bundle written only after
// the manifest preview and the explicit save (T1). The submit action
// opens the prefilled issue in the user's browser — ContextBraid itself
// sends nothing anywhere. Every change persists to the private local
// draft store, so the flow works offline (A2), and the pane is
// daemon-independent: it renders in every connection state.

import AppKit
import BraidDesign
import BraidUI
import SwiftUI

/// The workspace opener the production pipeline uses (the package keeps
/// the seam protocol-only so its tests record instead of launching a
/// browser).
struct WorkspaceURLOpener: FeedbackURLOpener {
    func open(_ url: URL) {
        NSWorkspace.shared.open(url)
    }
}

/// The M126 feedback pane: report a problem, suggest an adapter, request
/// a platform — with the preview showing exactly what will be shared.
struct FeedbackPane: View {
    @StateObject private var model: FeedbackViewModel
    @State private var copyNote: String?

    /// `daemonVersion` stays `nil` today: no settings view model retains
    /// the handshake capabilities, and the pane never guesses (INV-15) —
    /// the report answers "not answered" and `braid --version` prints the
    /// exact pair.
    init(daemonVersion: String?) {
        _model = StateObject(
            wrappedValue: FeedbackViewModel.production(
                daemonVersion: daemonVersion, opener: WorkspaceURLOpener()
            )
        )
    }

    var body: some View {
        Form {
            kindSection
            detailsSection
            doctorSection
            bundleSection
            previewSection
            sendSection
        }
        .formStyle(.grouped)
    }

    // MARK: T2 — the three flows

    private var kindSection: some View {
        Section("What kind of feedback?") {
            Picker("Flow", selection: Binding(
                get: { model.draft.kind },
                set: { model.select(kind: $0) }
            )) {
                ForEach(FeedbackKind.allCases) { kind in
                    Text(kind.title).tag(kind)
                }
            }
            .pickerStyle(.radioGroup)
            .accessibilityLabel("The feedback flow")
            Text("Every flow prefills its own issue template in your browser; the two request flows carry your words only.")
                .font(.caption)
                .foregroundStyle(BraidDesign.secondaryText)
        }
    }

    private var detailsSection: some View {
        Section("Details") {
            TextField("Title", text: Binding(
                get: { model.draft.title },
                set: { model.edit(title: $0) }
            ))
            .accessibilityLabel("The report's title")
            TextEditor(text: Binding(
                get: { model.draft.detail },
                set: { model.edit(detail: $0) }
            ))
            .frame(minHeight: 80)
            .accessibilityLabel("What happened")
            Text("Write what you saw and what you expected. Never paste conversation content, prompts or tokens — the report is yours to review below before anything opens.")
                .font(.caption)
                .foregroundStyle(BraidDesign.secondaryText)
        }
    }

    // MARK: T1 — the opt-in doctor summary

    private var doctorSection: some View {
        Section("Doctor summary (optional)") {
            Toggle(isOn: Binding(
                get: { model.draft.includeDoctorSummary },
                set: { model.setDoctorSummaryIncluded($0) }
            )) {
                Text("Include the doctor summary")
                Text("One line per check from `braid doctor` — versions, permissions and installation health. Off by default.")
            }
            switch model.doctor {
            case .idle:
                Text("Not run yet.")
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
            case .loading:
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text("Running the doctor…")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            case let .loaded(summary):
                Text(summary.sharedText)
                    .font(.system(.caption, design: .monospaced))
                    .textSelection(.enabled)
                    .foregroundStyle(summary.green ? BraidDesign.secondaryText : BraidDesign.coral)
                    .accessibilityLabel(
                        summary.green
                            ? "The doctor run passed without failures"
                            : "The doctor run reported failures: \(summary.failedIDs.joined(separator: ", "))"
                    )
            case let .unavailable(reason):
                Text(reason)
                    .font(.caption)
                    .foregroundStyle(BraidDesign.coral)
                    .accessibilityLabel("The doctor could not run: \(reason)")
            case .cliMissing:
                Text("The braid CLI was not found — install ContextBraid or run `braid doctor --json` from a terminal and paste what you need.")
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
            }
            Button("Run the doctor again") {
                Task { await model.loadDoctor() }
            }
            .disabled(model.doctor == .loading)
            .accessibilityLabel("Re-run the doctor for a fresh summary")
        }
    }

    // MARK: T1 — the consent-gated bundle

    private var bundleSection: some View {
        Section("Diagnostics bundle (explicit consent)") {
            Text("The bundle is a ZIP the doctor writes locally. Its contents are fixed and redacted: versions, the settings document with secrets redacted, the last 200 raw log lines through the redactor, and the anonymised topology (repository names hashed). Nothing uploads itself — you attach the file yourself.")
                .font(.caption)
                .foregroundStyle(BraidDesign.secondaryText)
            Button("Choose where to save the bundle…") {
                saveBundlePanel()
            }
            .disabled(model.bundle == .writing)
            .accessibilityLabel("Pick a destination and write the diagnostics bundle")
            switch model.bundle {
            case .idle:
                EmptyView()
            case .writing:
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text("Writing the bundle…")
                        .font(.caption)
                        .foregroundStyle(BraidDesign.secondaryText)
                }
            case let .written(path):
                Label("Written to \(path)", systemImage: "checkmark.circle")
                    .font(.caption)
                    .textSelection(.enabled)
            case let .failed(reason):
                Text(reason)
                    .font(.caption)
                    .foregroundStyle(BraidDesign.coral)
                    .accessibilityLabel("The bundle write failed: \(reason)")
            }
        }
    }

    // MARK: A1 — the exact preview

    private var previewSection: some View {
        Section("Preview — exactly what will be shared") {
            Text(model.previewText)
                .font(.system(.caption, design: .monospaced))
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityLabel("The exact report text that will be shared")
        }
    }

    // MARK: The send actions

    private var sendSection: some View {
        Section("Send") {
            Button("Open the prefilled GitHub issue") {
                model.submit()
                copyNote = nil
            }
            .keyboardShortcut(.defaultAction)
            .accessibilityLabel("Open the prefilled issue in your browser")
            if let rateNote = model.rateNote {
                Text(rateNote)
                    .font(.caption)
                    .foregroundStyle(BraidDesign.coral)
                    .accessibilityLabel("The rate limit note: \(rateNote)")
            }
            if let submissionNote = model.submissionNote {
                Text(submissionNote)
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
            }
            Button("Copy report text") {
                let pasteboard = NSPasteboard.general
                pasteboard.clearContents()
                pasteboard.setString(model.reportBodyText, forType: .string)
                copyNote = "The report text is on the clipboard — paste it into a new issue or an email."
            }
            .accessibilityLabel("Copy the report text to the clipboard")
            if let copyNote {
                Text(copyNote)
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
            }
            if let storageNote = model.storageNote {
                Text(storageNote)
                    .font(.caption)
                    .foregroundStyle(BraidDesign.coral)
            } else {
                Text("Drafts save automatically to the private Application Support directory and restore on reopen — the flow works offline (nothing is sent by ContextBraid itself; the issue opens in your browser).")
                    .font(.caption)
                    .foregroundStyle(BraidDesign.secondaryText)
            }
        }
    }

    /// The bundle destination is the user's explicit consent (T1): the
    /// manifest preview above is always visible first, the save panel is
    /// the only path, and the CLI confirms the file.
    private func saveBundlePanel() {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "contextbraid-support-bundle.zip"
        panel.canCreateDirectories = true
        panel.begin { response in
            guard response == .OK, let url = panel.url else { return }
            Task { await model.writeBundle(to: url) }
        }
    }
}
