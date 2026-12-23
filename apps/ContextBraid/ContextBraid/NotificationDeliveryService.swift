// `NotificationDeliveryService.swift` — the app side of the M111 delivery
// tail (`docs/milestones/M111.md` T1/T3): the subscribed app registers the
// `cb-agent-alert` categories and posts via `UNUserNotificationCenter`;
// the daemon routes every alert here first through the authenticated
// `notify.deliver` channel and falls back to the headless one-shot helper
// only when no app connection is subscribed. Click routing preserves the
// pre-M111 helper delegate's contract (A3): the default button and
// `cb-focus` raise the browser tab through the daemon's `tab.focus`,
// `cb-mute` arms the daemon's mute window.
//
// The same type serves the T2 one-shot fallback: launched with
// `notify-agent <json>` argv it posts that one alert and exits (A1: no
// process wakes periodically for notifications — this process never
// loops).

import AppKit
import BraidClient
import UserNotifications

@MainActor
final class NotificationDeliveryService: NSObject {
    private let client: BraidClient
    private var pumpTask: Task<Void, Never>?

    init(client: BraidClient) {
        self.client = client
        super.init()
    }

    /// Connects its own client session (many front-ends, one brain), takes
    /// the notification-center delegate seat and pumps the `notify.deliver`
    /// stream. Idempotent like the other launch-time surfaces.
    func start(clientVersion: String, socketPath: String) {
        guard pumpTask == nil else { return }
        let center = UNUserNotificationCenter.current()
        center.delegate = delegateHolder
        center.setNotificationCategories([Self.agentAlertCategory()])
        pumpTask = Task { [client] in
            // A failed daemon or subscribe is logged and ends the pump: the
            // daemon drops the subscription with the connection (REQ-036)
            // and the helper fallback covers delivery meanwhile.
            guard
                (try? await client.connect(
                    component: "notifications",
                    clientVersion: clientVersion,
                    socketPath: socketPath
                )) != nil,
                let stream = try? await client.subscribeNotifications()
            else { return }
            for await delivery in stream {
                await NotificationDeliveryService.post(delivery: delivery)
            }
        }
    }

    /// Stops the pump (idempotent; the daemon-side subscription dies with
    /// the connection).
    func stop() {
        pumpTask?.cancel()
        pumpTask = nil
    }

    /// The delegate sits in a nonisolated holder so the UNUserNotificationCenter
    /// callbacks (arbitrary queue) can hop onto the main actor.
    private let delegateHolder = NotificationDelegateHolder()

    /// The `cb-agent-alert` category: the two actions every agent alert
    /// carries since the pre-M111 helper (focus the tab / mute the repo).
    static func agentAlertCategory() -> UNNotificationCategory {
        UNNotificationCategory(
            identifier: "cb-agent-alert",
            actions: [
                UNNotificationAction(
                    identifier: "cb-focus",
                    title: NSLocalizedString("Focus tab", comment: "notification action"),
                    options: [.foreground]
                ),
                UNNotificationAction(
                    identifier: "cb-mute",
                    title: NSLocalizedString("Mute repository", comment: "notification action"),
                    options: []
                ),
            ],
            intentIdentifiers: [],
            options: []
        )
    }

    /// Builds the UN request: the daemon's rendered copy when the payload
    /// carries it (M112 T1 — locale, cleanup and truncation are decided
    /// daemon-side, "many front-ends, one brain"), the per-session thread
    /// identifier (M112 A2: notifications for the same session stack in
    /// one thread), the interruption level by kind (M112 T3) and the
    /// optional chart attachment (M112 T2). The user-info routing payload
    /// the delegate reads is unchanged, plus the session id.
    static func request(for delivery: NotificationDelivery) -> UNNotificationRequest {
        let content = UNMutableNotificationContent()
        if let rendered = delivery.rendered {
            content.title = rendered.title.isEmpty
                ? (delivery.repo_name.isEmpty ? "ContextBraid" : delivery.repo_name)
                : rendered.title
            content.subtitle = rendered.subtitle
            content.body = rendered.body.isEmpty ? delivery.raw_title : rendered.body
        } else {
            // Pre-M112 daemon: the legacy repo-name/raw-title projection.
            content.title = delivery.repo_name.isEmpty ? "ContextBraid" : delivery.repo_name
            content.body = delivery.raw_title
        }
        content.sound = .default
        content.categoryIdentifier = "cb-agent-alert"
        // M112 A2: thread per session when the reporter published one —
        // notifications for the same conversation stack in one banner.
        if let sessionId = delivery.session_id, !sessionId.isEmpty {
            content.threadIdentifier = "cb-session-\(sessionId)"
        } else {
            content.threadIdentifier = "cb-repo-\(delivery.repo_name)"
        }
        // M112 T3: time-sensitive may break through Focus, passive lands
        // in the history silently — the level the delivery tail computed.
        switch delivery.interruption {
        case .passive: content.interruptionLevel = .passive
        case .timeSensitive: content.interruptionLevel = .timeSensitive
        case .active: content.interruptionLevel = .active
        }
        // M112 T2: the optional repo chart. A failed attachment degrades
        // to a text-only notification (never blocks the alert, INV-15).
        if let attachment = delivery.attachment {
            if let image = try? UNNotificationAttachment(
                identifier: "cb-notification-image",
                url: URL(fileURLWithPath: attachment.path)
            ) {
                content.attachments = [image]
            }
        }
        var userInfo: [String: Any] = [
            "browser": delivery.browser,
            "window_id": NSNumber(value: delivery.window_id),
            "tab_id": NSNumber(value: delivery.tab_id),
            "repo_name": delivery.repo_name,
        ]
        if let sessionId = delivery.session_id {
            userInfo["session_id"] = sessionId
        }
        content.userInfo = userInfo
        let identifier =
            "cb-\(delivery.repo_name.replacingOccurrences(of: " ", with: "-"))-\(delivery.browser)-\(delivery.window_id)-\(delivery.tab_id)"
        return UNNotificationRequest(
            identifier: identifier, content: content, trigger: nil
        )
    }

    /// Posts one delivery through the notification center. A denied or
    /// undetermined authorization logs and drops the alert — the M111
    /// doctor check (`notifications.authorization`) and the M97 permissions
    /// center tell the user how to grant it (INV-15: honest, never a shell
    /// escape around the user's answer).
    static func post(delivery: NotificationDelivery) async {
        let center = UNUserNotificationCenter.current()
        let settings = await center.notificationSettings()
        guard settings.authorizationStatus == .authorized
            || settings.authorizationStatus == .provisional
            || settings.authorizationStatus == .ephemeral
        else { return }
        let request = Self.request(for: delivery)
        try? await center.add(request)
    }

    // MARK: One-shot fallback (M111 T2)

    /// The `notify-agent <json>` argv route: post the one alert and exit.
    /// Returns `false` (and does nothing) when the launch is a normal app
    /// launch. The notification identity rides the bundle (T4: bundle id,
    /// icon), and a click on the posted banner relaunches the app through
    /// LaunchServices, so the delegate answers there (A3).
    static func runOneShotIfLaunchedAsAgent() -> Bool {
        let arguments = CommandLine.arguments
        guard let marker = arguments.firstIndex(of: "notify-agent") else { return false }
        // The notification center needs the app runtime up before the
        // one-shot posts.
        _ = NSApplication.shared
        let json = marker + 1 < arguments.count ? arguments[marker + 1] : ""
        let delivery = json.data(using: .utf8).flatMap {
            try? JSONDecoder().decode(NotificationDelivery.self, from: $0)
        }
        if let delivery {
            let center = UNUserNotificationCenter.current()
            center.setNotificationCategories([Self.agentAlertCategory()])
            var settled = false
            center.requestAuthorization(options: [.alert, .sound, .badge]) { granted, _ in
                guard granted else {
                    settled = true
                    return
                }
                center.add(Self.request(for: delivery)) { _ in settled = true }
            }
            let deadline = Date().addingTimeInterval(3.0)
            while !settled && Date() < deadline {
                RunLoop.main.run(until: Date().addingTimeInterval(0.05))
            }
        }
        // A notify-agent launch (with or without a parsable payload) never
        // becomes a UI app: the helper contract is post-and-exit.
        exit(0)
    }
}

/// The `UNUserNotificationCenterDelegate` seat: hops every callback onto
/// the main actor and routes clicks through the daemon seams the helper
/// delegate used pre-M111.
final class NotificationDelegateHolder: NSObject, UNUserNotificationCenterDelegate {
    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let userInfo = response.notification.request.content.userInfo
        let string = { (key: String) -> String in
            (userInfo[key] as? String) ?? ""
        }
        let browser = string("browser")
        let windowId = (userInfo["window_id"] as? NSNumber)?.int64Value ?? 0
        let tabId = (userInfo["tab_id"] as? NSNumber)?.int64Value ?? 0
        let repoName = string("repo_name")
        let actionId = response.actionIdentifier
        Task { @MainActor in
            await NotificationActionRouter.route(
                actionId: actionId, browser: browser, windowId: windowId,
                tabId: tabId, repoName: repoName
            )
            completionHandler()
        }
    }
}

/// The click routing table: the M111 app channel keeps the pre-M111
/// helper's behaviour — mute the repository for 30 minutes (`cb-mute`) or
/// focus the tab (default action and `cb-focus`, via the daemon's
/// `tab.focus`); a banner without tab payload has nothing to route.
@MainActor
enum NotificationActionRouter {
    /// The app-owned client the router rides (one session per launch; the
    /// service's own session stays busy with the delivery stream).
    static var client: BraidClient?

    static func route(
        actionId: String, browser: String, windowId: Int64, tabId: Int64,
        repoName: String
    ) async {
        if actionId == "cb-mute" && !repoName.isEmpty {
            _ = try? await client?.muteRepo(name: repoName, durationMs: 30 * 60 * 1000)
            return
        }
        if tabId > 0 && !browser.isEmpty {
            _ = try? await client?.focusTab(
                browser: browser, profileId: nil, windowId: windowId, tabId: tabId
            )
        }
    }
}
