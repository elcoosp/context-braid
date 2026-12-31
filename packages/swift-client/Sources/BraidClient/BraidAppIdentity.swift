// `BraidAppIdentity.swift` — the host app's release version, read from the
// bundle's `CFBundleShortVersionString` instead of a hand-mirrored literal.
//
// The app, view models and App Intents all present this as the M23 handshake
// client version. Reading the built bundle keeps them aligned with the
// release train (scripts/sync-version.mjs / xtask version-check) instead of
// drifting when the workspace bumps.

import Foundation

/// The host bundle's release version; `0.0.0` for a bare test runner with no
/// app Info.plist (the handshake still sends a valid semver string).
public enum BraidAppIdentity {
    public static var version: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.0.0"
    }
}
