// `PermissionsViewModel.swift` — the live pipeline behind the permissions
// center (M97, `docs/milestones/M97.md`).
//
// Drives one [`BraidSessionClient`] exactly like the other windows do
// (many front-ends, one brain): the center runs its own client session and
// every read is the daemon's fresh `permissions.describe` probe answer —
// the daemon re-probes per call, so the A1 on-return refresh (the app
// calls [`refresh()`] when it becomes active) reflects a state transition
// immediately, well inside the 2 s window. No timers, no cached states:
// the reads ride start, the explicit refresh and the activation hook.
//
// T3's just-in-time policy lives in what this view model never does: it
// issues no write, no grant request and no TCC-adjacent call — the only
// prompt path is the user's own Grant button opening the daemon-provided
// System Settings deep link, and the daemon probes preflight-only.

import BraidClient
import Foundation

/// Drives one [`BraidSessionClient`] and publishes the permissions state.
@MainActor
public final class PermissionsViewModel: ObservableObject {
    /// The derived state the window renders; starts honestly empty.
    @Published public private(set) var state: PermissionsState = .empty
    @Published public private(set) var connection: ConnectionState = .idle
    @Published public private(set) var lastError: String?

    private let client: any BraidSessionClient

    public init(client: any BraidSessionClient) {
        self.client = client
    }

    /// Opens the session and loads the probe answer. A failed read leaves
    /// the window honestly disconnected (INV-15) — the center renders the
    /// empty state and the error, never a local guess.
    public func start(clientVersion: String, socketPath: String) async {
        connection = .connecting
        do {
            let capabilities = try await client.openSession(
                role: .app, component: "app", clientVersion: clientVersion
            )
            if let verdict = capabilities.compatibility, verdict.status != .ok {
                connection = .degraded(reason: verdict.reason)
            } else {
                connection = .live
            }
            let described = try await client.describePermissions()
            lastError = nil
            state = PermissionsDerivation.derive(described)
        } catch {
            connection = .failed(PermissionsViewModel.describe(error))
            lastError = PermissionsViewModel.describe(error)
        }
    }

    /// Re-reads the probe answer (the window's refresh action AND the A1
    /// on-return hook — the app calls this when it becomes active, so a
    /// permission the user granted or revoked in System Settings is
    /// reflected immediately; the daemon re-probes per call).
    public func refresh() async {
        do {
            let described = try await client.describePermissions()
            lastError = nil
            state = PermissionsDerivation.derive(described)
        } catch {
            lastError = PermissionsViewModel.describe(error)
            state = .empty
        }
    }

    /// Tears the session down (idempotent); the window falls back to the
    /// honest empty state.
    public func stop() async {
        await client.close()
        connection = .idle
        state = .empty
    }

    /// The error copy the window surfaces (short, technical, English —
    /// the same convention the other view models use).
    private static func describe(_ error: Error) -> String {
        if let clientError = error as? BraidClientError {
            return String(describing: clientError)
        }
        return error.localizedDescription
    }
}
