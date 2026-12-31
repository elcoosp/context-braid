// `URLActionRouter.swift` — the M99 T1 app-side URL executor
// (`docs/milestones/M99.md`). The app's `onOpenURL` hands every parsed
// `braid://` action here; the router resolves it over the live daemon
// data and rides the exact seam the resolver names.
//
// Design (ADR 0020 §5, the M98 `HotKeyService` idiom): the router owns
// one client session (lazily opened, reused across actions, reopened on
// failure) and no decisions — the pure
// `BraidURLActionResolver` + the shared `BraidSessionClient.perform`
// seam carry the logic, so the URL route and the App Intents hit the
// same daemon calls. The window routes (`session`) are the app's: the
// handlers the app installs open the M95 detail window.
//
// The grammar (`BraidURLAction.parse`) and the confirmation gate live
// with the caller: T1 requires the confirmation dialog for
// state-changing actions from untrusted sources, and only the app can
// present one — the router is invoked after the user confirmed (or for
// routes that need no confirmation at all).

import BraidClient
import BraidUI
import Foundation

/// The M99 URL action executor.
@MainActor
final class URLActionRouter {
    /// The client the URL actions ride (its own session, like every
    /// surface in the app — many front-ends, one brain).
    let client: BraidClient

    /// The window ids the navigation routes open (the app installs both).
    var openWindowHandler: ((String) -> Void)?
    /// Hands the parsed session id to the M95 detail model.
    var sessionDetailHandler: ((String) -> Void)?

    /// The honest failure surface (INV-15): a failed URL action never
    /// flips local state; the reason lands here.
    private(set) var lastError: String?

    private var sessionOpen = false
    private var activeSocketPath: String?

    init(client: BraidClient = BraidClient(transport: PosixSocketTransport())) {
        self.client = client
    }

    /// Runs one parsed action. Confirmation is the caller's job
    /// (`requiresConfirmation` → the app's dialog); everything that
    /// arrives here executes.
    func run(_ action: BraidURLAction, socketPath: String) async {
        // The window routes never touch the daemon: the detail window's
        // own model fetches, and the Settings scene's `onOpenURL` owns
        // the settings route through the same grammar (M96).
        if case let .session(id) = action {
            sessionDetailHandler?(id)
            openWindowHandler?(ContextBraidApp.sessionDetailWindowID)
            return
        }
        do {
            try await ensureSession(socketPath)
            // The resolver reads exactly the data the action needs: the
            // dashboard for focus routes, the M132 catalogue for
            // artifacts; everything else resolves from the action alone.
            let payload: DashboardPayload
            let artifacts: [ArtifactSummary]
            switch action {
            case .focusRepo:
                payload = try await client.getDashboard()
                artifacts = []
            case .artifact:
                payload = DashboardPayload(projects: [], sessions: nil)
                artifacts = (try? await client.listArtifacts(limit: Self.artifactScanLimit)) ?? []
            default:
                payload = DashboardPayload(projects: [], sessions: nil)
                artifacts = []
            }
            let resolved = BraidURLActionResolver.resolve(
                action, payload: payload, artifacts: artifacts
            )
            try await client.perform(resolved, socketPath: socketPath)
            lastError = nil
        } catch {
            // The session may have died mid-run: the next action reopens.
            sessionOpen = false
            lastError = URLActionRouter.describe(error)
        }
    }

    /// The version the app hands `openSession` (the M23 handshake
    /// identity, mirrored from `ContextBraidApp.clientVersion`).
    static let defaultClientVersion = BraidAppIdentity.version

    /// The M132 catalogue page the artifact route scans (the same bound
    /// the cockpit's read uses).
    static let artifactScanLimit: UInt32 = 200

    private func ensureSession(_ socketPath: String) async throws {
        if sessionOpen, activeSocketPath == socketPath { return }
        if sessionOpen { await client.close() }
        _ = try await client.openSession(
            role: .app, component: "app", clientVersion: Self.defaultClientVersion
        )
        activeSocketPath = socketPath
        sessionOpen = true
    }

    /// One-line error description for the honest failure surfaces.
    private static func describe(_ error: Error) -> String {
        if let clientError = error as? BraidClientError {
            return clientError.description
        }
        return "\(error)"
    }
}
