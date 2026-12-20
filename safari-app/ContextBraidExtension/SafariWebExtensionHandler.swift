//
//  SafariWebExtensionHandler.swift
//  ContextBraid Extension
//
//  M48 T1 (`docs/milestones/M48.md`) — the converter-shaped handler the
//  Safari WebKit host calls for every `runtime.sendNativeMessage`. The
//  message is wrapped into a protocol-v2 envelope, rides the App Group
//  rendezvous to the daemon's UDS socket, and the reply is unwrapped into
//  the v1 shape the worker's `AckLink` resolves. Failures answer locally
//  with the braid-host `E`-code mapping — never a fabricated ack (H-062).
//

import Foundation
import SafariServices

/// The userInfo key the WebKit host puts the JS message under (the
/// converter template's own constant).
let SFExtensionMessageKey = "message"

/// The protocol bridge behind the handler (one stateless instance per
/// process; every request resolves, connects, exchanges, closes).
final class BridgeService {

    static let shared = BridgeService()

    private let link: DaemonLink
    private let clientVersion: String

    init(link: DaemonLink = .production(), clientVersion: String? = nil) {
        self.link = link
        self.clientVersion = clientVersion
            ?? Bundle(for: BridgeService.self)
                .object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
            ?? "0.0.0"
    }

    /// The Safari options-page probe the converter answers: whether the
    /// containing app can run extensions. Honest even when the daemon is
    /// down — this is about the container, not the socket (INV-15).
    func respond(to message: [String: Any]?) -> [String: Any] {
        let type = message?["type"] as? String
        if type == nil || type == "contextbraid-status" {
            return [
                "type": "contextbraid-status",
                "resp": [
                    "appNativeMessagingEnabled": true,
                    "protocol": "v2",
                    "client_version": clientVersion,
                ],
            ]
        }

        let requestId = message?["id"] as? String

        // 1. Wrap the v1 payload into the v2 catalogue envelope.
        let requestLine: String
        switch EnvelopeBridge.wrap(requestId: requestId ?? "", payload: message ?? [:]) {
        case .success(let line): requestLine = line
        case .failure(let error): return Self.errorReply(requestId: requestId, error: error)
        }

        // 2. The App Group + UDS exchange (hello first — the stateless
        //    handler carries its own handshake per request).
        let exchange: DaemonExchange
        switch link.exchange(
            hello: EnvelopeBridge.hello(clientVersion: clientVersion),
            requestLine: requestLine,
            requestId: requestId ?? ""
        ) {
        case .success(let resolved): exchange = resolved
        case .failure(let error): return Self.errorReply(requestId: requestId, error: error)
        }

        // 3. Unwrap the reply into the v1 shape (events → honest error:
        //    the container connection forwards replies only).
        if let reply = EnvelopeBridge.unwrap(requestId: requestId ?? "", replyLine: exchange.replyLine) {
            return reply
        }
        return Self.errorReply(
            requestId: requestId,
            error: .malformedReply(detail: "the daemon reply is not a request response")
        )
    }

    /// The local error shape (`unwrap_reply`'s error arm): the request id
    /// rides when there was one, the code/message name the failure.
    private static func errorReply(requestId: String?, error: LinkError) -> [String: Any] {
        var reply: [String: Any] = [
            "type": "error",
            "code": error.code,
            "message": error.message,
        ]
        if let requestId { reply["id"] = requestId }
        return reply
    }
}

/// The NSExtensionRequestHandling entry point (the converter's shape).
class SafariWebExtensionHandler: NSObject, NSExtensionRequestHandling {

    override func beginRequest(with context: NSExtensionContext) {
        super.beginRequest(with: context)
        let item = context.inputItems.first as? NSExtensionItem
        let message = item?.userInfo?[SFExtensionMessageKey] as? [String: Any]

        // The exchange is blocking POSIX I/O with deadlines — run it off
        // the host's dispatch queue and complete when the reply (or the
        // honest error) is in hand.
        DispatchQueue.global(qos: .userInitiated).async {
            let response = BridgeService.shared.respond(to: message)
            let responseItem = NSExtensionItem()
            responseItem.userInfo = [SFExtensionMessageKey: response]
            context.completeRequest(returningItems: [responseItem], completionHandler: nil)
        }
    }
}
