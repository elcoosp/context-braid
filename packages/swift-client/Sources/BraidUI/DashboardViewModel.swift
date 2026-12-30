// `DashboardViewModel.swift` — the connect/subscribe pipeline the app
// surfaces render (M90 A1: "App launches, connects to the daemon and shows
// the live dashboard JSON in a debug view").
//
// @MainActor observable state over any [`BraidSessionClient`] (real
// `BraidClient` in the app, `BraidClientFake` in previews). INV-15: the
// connection state is honest — `connecting`, `live`, `degraded` (M23
// verdict) and `failed` are distinct.

import BraidClient
import Foundation
import SwiftUI

/// The honest connection lifecycle the UI renders.
public enum ConnectionState: Equatable {
    /// No session yet.
    case idle
    /// A session is being established.
    case connecting
    /// The session is open and a subscription is live.
    case live
    /// The session opened but the compatibility verdict degraded features.
    case degraded(reason: String)
    /// The last connect attempt failed.
    case failed(String)
}

/// Drives one [`BraidSessionClient`] and publishes the dashboard state.
@MainActor
public final class DashboardViewModel: ObservableObject {
    @Published public private(set) var state: ConnectionState = .idle
    @Published public private(set) var payload: DashboardPayload?
    @Published public private(set) var capabilities: SessionCapabilities?
    @Published public private(set) var lastError: String?

    /// The pretty-printed dashboard JSON the debug view shows (M90 A1).
    public var dashboardJSON: String {
        guard let payload else { return "// not connected" }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        guard let data = try? encoder.encode(payload) else {
            return "// encode failed"
        }
        return String(data: data, encoding: .utf8) ?? "// encode failed"
    }

    private let client: any BraidSessionClient
    private var feedTask: Task<Void, Never>?

    public init(client: any BraidSessionClient) {
        self.client = client
    }

    deinit {
        feedTask?.cancel()
    }

    /// Connects, subscribes and keeps folding updates until cancelled.
    /// The reconnect/backoff contract lives in `BraidClient.connect`;
    /// the view model surfaces its honest failure when attempts exhaust.
    public func start(clientVersion: String, socketPath: String) async {
        state = .connecting
        do {
            let capabilities = try await client.openSession(
                role: .app, component: "app", clientVersion: clientVersion
            )
            self.capabilities = capabilities
            if let verdict = capabilities.compatibility, verdict.status != .ok {
                state = .degraded(reason: verdict.reason)
            } else {
                state = .live
            }
            let updates = try await client.subscribeDashboard(includeSnapshot: true)
            var iterator = updates.makeAsyncIterator()
            if let first = await iterator.next() {
                apply(update: first)
            }
            feedTask = Task { [weak self] in
                while let update = await iterator.next() {
                    self?.apply(update: update)
                }
            }
        } catch {
            state = .failed(Self.describe(error))
            lastError = Self.describe(error)
        }
    }

    /// Tears the session down (idempotent).
    public func stop() async {
        feedTask?.cancel()
        feedTask = nil
        await client.unsubscribeDashboard()
        await client.close()
        state = .idle
        payload = nil
    }

    private func apply(update: DashboardUpdate) {
        payload = update.payload
    }

    /// One-line error description for the debug surface.
    private static func describe(_ error: Error) -> String {
        if let clientError = error as? BraidClientError {
            return clientError.description
        }
        return "\(error)"
    }
}
