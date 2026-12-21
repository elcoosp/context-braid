// M91 T1/T4 (`docs/milestones/M91.md`) — the app-side login-item service.
//
// The Rust installer embeds the daemon's launch-agent plist inside the app
// bundle (`Contents/Library/LaunchAgents/com.contextbraid.daemon.plist`,
// pinned by `crates/braid-cli/src/installer/login_item.rs`
// `AGENT_PLIST_NAME` — the two constants must never drift). This module is
// the registrar: `SMAppService.agent(plistName:)` turns that file into the
// system-managed login item, `unregister()` removes it from the boot path
// and `status` maps Apple's authorization states onto the honest states the
// menu bar (M92) and onboarding (M119) render.
//
// ADR 0020 §2: the app owns the registration; a UI crash never takes the
// daemon down. The `LoginItemRegistrar` seam exists for the deterministic
// tests (M2's fake-platform discipline) — the production registrar calls
// the real `SMAppService`, compiled by the `swift-client` CI leg on macOS.
//
// The "Quit completely" flow (M91 T4) is `unregister()` + `braid daemon
// quit` (the IPC seam `crates/braid-cli/tests/daemon_quit.rs` pins): the
// login item leaves the boot path first, then the daemon drains through the
// same graceful shutdown SIGINT uses.

import Foundation
import ServiceManagement

/// The lifecycle state of the daemon login item (INV-15: honest state —
/// the UI distinguishes live, needs-approval and absent).
public enum LoginItemState: Equatable {
    /// Registered and approved: the daemon starts at login.
    case enabled
    /// Registered but waiting for the user to approve it in System Settings
    /// (SMAppService.register() can leave the item here when the user has
    /// not confirmed the new background item yet).
    case requiresApproval
    /// The plist is in the bundle but nothing is registered.
    case notRegistered
    /// The system cannot resolve the registration (plist missing or the
    /// bundle identity changed — the app should re-register).
    case notFound
}

/// The registration seam — the production instance wraps `SMAppService`;
/// tests substitute a deterministic fake (M2/M24 discipline: no sleeps, no
/// system dialogs in CI).
public protocol LoginItemRegistrar: Sendable {
    /// Registers the daemon agent with the system (SMAppService.register).
    /// Throws when the system refuses (unsigned bundle, bad plist).
    func register() throws
    /// Removes the daemon agent from the boot path
    /// (SMAppService.unregister). Throws when nothing is registered.
    func unregister() throws
    /// The system's current authorization state for the agent.
    func status() throws -> LoginItemState
}

/// The production registrar over the real `SMAppService` (macOS 13+; the
/// package floor is macOS 14 per ADR 0020 §3). Never called in tests —
/// the CI macOS leg compiles it and the app links it.
public struct SMAppServiceRegistrar: LoginItemRegistrar {
    /// The plist file name inside `Contents/Library/LaunchAgents/` — the
    /// same bytes the Rust installer embeds (`AGENT_PLIST_NAME`).
    public let plistName: String

    public init(plistName: String = LoginItemService.defaultPlistName) {
        self.plistName = plistName
    }

    public func register() throws {
        try service().register()
    }

    public func unregister() throws {
        try service().unregister()
    }

    public func status() throws -> LoginItemState {
        LoginItemService.map(service().status)
    }

    private func service() -> SMAppService {
        SMAppService.agent(plistName: plistName)
    }
}

/// The "Launch at login" service (M91 T4): a thin, testable façade over
/// the registrar that maps approval states onto UI guidance.
public struct LoginItemService: Sendable {
    /// `com.contextbraid.daemon.plist` — mirrors
    /// `braid_cli::installer::login_item::AGENT_PLIST_NAME`.
    public static let defaultPlistName = "com.contextbraid.daemon.plist"

    private let registrar: any LoginItemRegistrar

    public init(registrar: any LoginItemRegistrar = SMAppServiceRegistrar()) {
        self.registrar = registrar
    }

    /// The current launch-at-login state; an unknown system answer maps to
    /// `.notRegistered` only when the system says so explicitly — errors
    /// propagate (the UI shows the error, never a silent guess).
    public func state() throws -> LoginItemState {
        try registrar.status()
    }

    /// M91 T4 "Launch at login": registers the daemon agent. After a
    /// successful registration the item may still need explicit approval —
    /// the caller reads `state()` and surfaces `guidance` when it maps to
    /// `.requiresApproval` (A1's approval flow).
    public func enable() throws {
        try registrar.register()
    }

    /// M91 T4 "Quit completely" (first half): removes the daemon from the
    /// boot path. The caller then stops the running daemon over the IPC
    /// quit seam; uninstall flows call this before removing the bundle.
    public func disable() throws {
        try registrar.unregister()
    }

    /// Maps `SMAppService.AuthorizationState` onto [`LoginItemState`].
    /// Public so the production registrar shares one mapping with tests.
    public static func map(_ authorization: SMAppService.AuthorizationState) -> LoginItemState {
        switch authorization {
        case .enabled: .enabled
        case .requiresApproval: .requiresApproval
        case .notRegistered: .notRegistered
        case .notFound: .notFound
        @unknown default: .notRegistered
        }
    }

    /// The user-facing guidance for one state (A1 "approval flow handled"):
    /// what the menu bar / onboarding surfaces next. Stable English copy —
    /// localization joins the M92/M119 UI pipeline.
    public func guidance(for state: LoginItemState) -> String {
        switch state {
        case .enabled:
            "ContextBraid starts when you log in."
        case .requiresApproval:
            "Approve ContextBraid in System Settings → General → Login Items to start the daemon at login."
        case .notRegistered:
            "Launch at login is off."
        case .notFound:
            "ContextBraid cannot find its login item — reinstall or toggle Launch at login to repair it."
        }
    }
}
