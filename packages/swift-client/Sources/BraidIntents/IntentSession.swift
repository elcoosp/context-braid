// `IntentSession.swift` — the shared short-lived daemon session every
// AppIntent `perform()` opens (the app's `BraidIntentDaemon` idiom,
// moved to the package so the app target, the widget extension and the
// Control Center control all run the SAME intent types through the SAME
// seam — M118 moved the M117 intents here when the extension target
// needed them too).
//
// A Shortcuts/widget invocation is user-initiated, so the per-perform
// connect cost is the honest price; the session closes on the way out
// either way.

import BraidClient
import Foundation

/// The client identity the intents present (the same version string the
/// menu bar's `MenuBarViewModel.defaultClientVersion` carries — the
/// hand-mirror the release train updates; sync-version.mjs owns the
/// package.json/Cargo.toml sources this mirrors).
public enum BraidIntentDefaults {
    public static let clientVersion = "0.5.0-beta.1"
}

/// Runs `body` against a fresh app-role client session, closing it on
/// the way out either way.
public enum BraidIntentSession {
    public static func withSession<T>(
        clientVersion: String = BraidIntentDefaults.clientVersion,
        _ body: (BraidClient) async throws -> T
    ) async throws -> T {
        let client = BraidClient(transport: PosixSocketTransport())
        do {
            _ = try await client.openSession(
                role: .app, component: "app", clientVersion: clientVersion
            )
            let value = try await body(client)
            await client.close()
            return value
        } catch {
            await client.close()
            throw error
        }
    }
}
