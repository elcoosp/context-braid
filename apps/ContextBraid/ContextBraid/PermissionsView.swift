// `PermissionsView.swift` — the permissions center window (M97,
// `docs/milestones/M97.md`: "One place that explains, requests and
// verifies every system permission and what degrades without it").
//
// The window renders the daemon's honest `permissions.describe` answer —
// one row per tracked permission with its tri-state, why the cockpit
// needs it, the documented reduced-mode behaviour (A2), the stale-grant
// banner (T2) and the Grant button opening the System Settings deep link
// the daemon serves. The A1 live re-check rides NSApplication's
// `didBecomeActive` notification: every return to the app is one more
// honest read, and the daemon re-probes per call — no timers, no cached
// states. T3: the window never prompts anything itself; the only
// grant path is the user's own button opening System Settings.

import BraidUI
import BraidClient
import SwiftUI

/// The permissions center: one place that explains, requests and verifies
/// every system permission and what degrades without it.
struct PermissionsView: View {
    @ObservedObject var model: PermissionsViewModel

    var body: some View {
        NavigationStack {
            Group {
                if model.state.rows.isEmpty {
                    emptyState
                } else {
                    rowsList
                }
            }
            .navigationTitle("Permissions")
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button("Refresh") {
                        Task { await model.refresh() }
                    }
                    .keyboardShortcut("r", modifiers: .command)
                    .disabled(model.connection != .live)
                }
            }
        }
        .frame(minWidth: 520, minHeight: 380)
        // A1: the re-check on return — every app activation re-reads the
        // daemon's fresh probe answer (well inside the 2 s window; the
        // daemon re-probes per call).
        .onReceive(NotificationCenter.default.publisher(
            for: NSApplication.didBecomeActiveNotification
        )) { _ in
            guard model.connection == .live else { return }
            Task { await model.refresh() }
        }
        .task {
            if model.connection == .idle {
                await model.start(
                    clientVersion: ContextBraidApp.clientVersion,
                    socketPath: BraidClient.defaultSocketPath()
                )
            }
        }
    }

    /// The honest empty state: no probe run answered yet (the center
    /// renders the error, never a guess — INV-15).
    @ViewBuilder
    private var emptyState: some View {
        VStack(spacing: 12) {
            switch model.connection {
            case .failed(let reason), .degraded(let reason):
                Text(reason)
                    .font(.callout)
                    .foregroundStyle(.secondary)
            case .connecting:
                ProgressView().controlSize(.small)
            default:
                Text("The daemon has not answered a probe run yet.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            if let error = model.lastError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
        }
        .padding()
    }

    /// The rows: one permission per card — status, why, what degrades, the
    /// stale banner and the Grant button.
    private var rowsList: some View {
        List {
            ForEach(model.state.rows) { row in
                PermissionRowView(row: row)
            }
            if let error = model.lastError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .listStyle(.inset)
    }
}

/// One permission's card (M97 T1): the status, why needed, what stops
/// working, the T2 stale banner and the Grant button with the daemon's
/// deep link.
struct PermissionRowView: View {
    let row: PermissionRow

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Image(systemName: symbolName)
                    .foregroundStyle(tint)
                    // M120 T1: the glyph duplicates the status word and the
                    // title — decorative for VoiceOver, never a second stop.
                    .accessibilityHidden(true)
                Text(title).font(.headline)
                Spacer()
                statusBadge
            }
            Text(row.why)
                .font(.callout)
                .foregroundStyle(.primary)
            if !row.degrades.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(row.degrades, id: \.self) { degrade in
                        Text("• \(degrade)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.leading, 4)
            }
            if row.stale {
                Label(
                    "This grant predates the last update — re-grant it if window tracking misbehaves.",
                    systemImage: "exclamationmark.triangle"
                )
                .font(.caption)
                .foregroundStyle(.orange)
            }
            HStack {
                Button("Grant…") {
                    // The Grant action opens the daemon-provided System
                    // Settings pane (T1's deep link; the prompt itself is
                    // macOS's, raised by the first real use — T3's
                    // just-in-time policy).
                    if let url = URL(string: row.deepLink) {
                        NSWorkspace.shared.open(url)
                    }
                }
                .disabled(row.state == "granted" && !row.stale)
                .accessibilityLabel("Grant \(title) permission")
                .accessibilityHint("Opens the matching System Settings pane")
                Spacer()
                Text(row.guidanceKey)
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
                    .textSelection(.enabled)
            }
        }
        .padding(.vertical, 2)
    }

    private var title: String {
        switch row.kind {
        case "accessibility": "Accessibility"
        case "screen_recording": "Screen Recording"
        default: row.kind
        }
    }

    private var symbolName: String {
        switch row.kind {
        case "accessibility": "accessibility"
        case "screen_recording": "rectangle.on.rectangle"
        default: "lock.shield"
        }
    }

    private var tint: Color {
        switch row.state {
        case "granted": .green
        case "denied": .red
        default: .secondary
        }
    }

    /// The honest status badge (INV-15: unknown is its own state).
    @ViewBuilder
    private var statusBadge: some View {
        if row.stale {
            Text("Stale")
                .font(.caption)
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(.orange.opacity(0.15), in: Capsule())
        }
        Text(row.statusTitle)
            .font(.caption)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(tint.opacity(0.15), in: Capsule())
    }
}
