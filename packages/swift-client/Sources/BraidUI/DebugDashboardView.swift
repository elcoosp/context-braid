// `DebugDashboardView.swift` — the M90 A1 debug surface: "App launches,
// connects to the daemon and shows the live dashboard JSON in a debug
// view". The full cockpit is M93; this scaffold proves the client seam
// end to end and gives every later milestone a live state to build on.

import BraidClient
import BraidDesign
import SwiftUI

/// The debug dashboard: honest connection state, per-project rows and the
/// raw live JSON in a monospaced scroll (INV-15: never presenting unknown
/// as idle).
public struct DebugDashboardView: View {
    @ObservedObject var model: DashboardViewModel

    public init(model: DashboardViewModel) {
        self.model = model
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: BraidDesign.spacing) {
            stateHeader
            if let capabilities = model.capabilities {
                capabilityRow(capabilities)
            }
            projectRows
            ScrollView {
                Text(model.dashboardJSON)
                    .font(BraidDesign.debugFont())
                    .foregroundStyle(BraidDesign.secondaryText)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .textSelection(.enabled)
            }
        }
        .padding(BraidDesign.spacing)
        .background(BraidDesign.background)
        .frame(minWidth: 480, minHeight: 320)
        // M120 T1: the debug surface announces itself and the raw JSON
        // region stays one readable stop.
        .accessibilityElement(children: .contain)
        .accessibilityLabel("ContextBraid debug dashboard, live protocol state")
    }

    @ViewBuilder
    private var stateHeader: some View {
        HStack(spacing: BraidDesign.spacing / 2) {
            Circle()
                .fill(stateColor)
                .frame(width: 10, height: 10)
            Text(stateLabel)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Color.white)
            if case let .degraded(reason) = model.state {
                Text(reason)
                    .font(.system(size: 11))
                    .foregroundStyle(BraidDesign.coral)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            Spacer(minLength: 0)
        }
    }

    @ViewBuilder
    private func capabilityRow(_ capabilities: SessionCapabilities) -> some View {
        Text("daemon \(capabilities.daemon_version) · protocol \(capabilities.protocol) · heartbeat \(capabilities.heartbeat_ms) ms")
            .font(.system(size: 11))
            .foregroundStyle(BraidDesign.secondaryText)
    }

    @ViewBuilder
    private var projectRows: some View {
        let projects = model.payload?.projects ?? []
        if projects.isEmpty {
            Text("no repositories on the dashboard yet")
                .font(.system(size: 12))
                .foregroundStyle(BraidDesign.secondaryText)
        } else {
            ForEach(projects, id: \.repo_path) { project in
                HStack(spacing: BraidDesign.spacing / 2) {
                    Circle()
                        .fill((project.has_alert) ? BraidDesign.coral : BraidDesign.cyan)
                        .frame(width: 8, height: 8)
                    Text(project.repo_name)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(Color.white)
                    Text(project.git_branch ?? "")
                        .font(.system(size: 11))
                        .foregroundStyle(BraidDesign.secondaryText)
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 2)
            }
        }
    }

    private var stateColor: Color {
        switch model.state {
        case .idle: return BraidDesign.secondaryText
        case .connecting: return BraidDesign.cyan
        case .live: return BraidDesign.cyan
        case .degraded: return BraidDesign.coral
        case .failed: return BraidDesign.coral
        }
    }

    private var stateLabel: String {
        switch model.state {
        case .idle: return "Idle"
        case .connecting: return "Connecting…"
        case .live: return "Live"
        case .degraded: return "Degraded"
        case .failed: return "Failed"
        }
    }
}

/// The debug preview surface the app's `#Preview` and SwiftUI previews
/// render against the [`BraidClientFake`] (M90 T4).
public extension DashboardViewModel {
    /// A preview model over a scripted fake with one live project.
    static func preview() -> DashboardViewModel {
        let project = ProjectWorkspace(
            repo_name: "context-braid",
            repo_path: "/Users/braid/context-braid",
            tabs: [
                TabContextPayload(
                    browser: "chrome",
                    window_id: 1,
                    tab_id: 2,
                    url: "https://claude.ai/chat/preview",
                    title: "Refactor the discovery engine",
                    context_snippet: "",
                    status: .working,
                    updated_at_ms: 1
                )
            ],
            has_alert: false,
            git_branch: "feat/m90-swift-client"
        )
        let fake = BraidClientFake()
        fake.seed(
            capabilities: SessionCapabilities(
                compatibility: nil,
                daemon_version: "0.5.0-beta.1",
                events: ["dashboard.updated"],
                features: [],
                heartbeat_ms: 15_000,
                max_frame: 4_194_304,
                protocol: "v2",
                server_time_ms: 1
            )
        )
        fake.seed(
            dashboard: DashboardPayload(projects: [project], sessions: nil)
        )
        let model = DashboardViewModel(client: fake)
        return model
    }
}
