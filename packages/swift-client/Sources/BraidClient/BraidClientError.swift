// `BraidClientError.swift` — the client's error surface (M90 T2).
//
// REQ-011: coded `ProtocolError` rejections surface as-is so the UI can
// render the registry title/remedy (M29); transport and timeout failures
// carry the method they hit for context. ADR 0003: the wire never closes
// the connection on a handler error, so an error envelope is a typed
// rejection, not a disconnect.

import Foundation

/// The failures a protocol v2 request can produce.
public enum BraidClientError: Error, Sendable, Equatable {
    /// The daemon answered a coded error envelope (REQ-007/REQ-011).
    case protocolError(ProtocolError)
    /// The request outlived its per-request timeout.
    case requestTimeout(method: String)
    /// The transport failed while the request was in flight.
    case transport(String)
    /// The connection dropped before the request completed.
    case disconnected

    /// The registry code when this is a coded rejection (`E1xxx`–`E5xxx`).
    public var code: UInt16? {
        if case let .protocolError(error) = self { return error.code }
        return nil
    }
}

extension BraidClientError: CustomStringConvertible {
    public var description: String {
        switch self {
        case let .protocolError(error):
            return "E\(error.code): \(error.message)"
        case let .requestTimeout(method):
            return "request \(method) timed out"
        case let .transport(reason):
            return "transport failure: \(reason)"
        case .disconnected:
            return "the daemon connection dropped"
        }
    }
}
