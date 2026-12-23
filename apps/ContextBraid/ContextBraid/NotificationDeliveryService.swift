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
        // M115 T1: the withdrawal pump — the lifecycle manager's
        // `notify.withdraw` events remove the delivered banners (A1: focus,
        // resume, mute, session end, expiry).
        pumpTask = Task { [client] in
            guard
                (try? await client.connect(
                    component: "notifications",
                    clientVersion: clientVersion,
                    socketPath: socketPath
                )) != nil,
                let stream = try? await client.subscribeWithdrawals()
            else { return }
            let center = UNUserNotificationCenter.current()
            for await withdrawal in stream {
                let ids = withdrawal.identifiers
                guard !ids.isEmpty else { continue }
                center.removeDeliveredNotifications(withIdentifiers: ids)
            }
        }
    }

    /// Stops the pump (idempotent; the daemon-side subscription dies with
    /// the connection).
    func stop() {
        pumpTask?.cancel()
        pumpTask = nil
    }

    /// M114 T1/A2: maps the daemon-stamped sound onto the platform sound
    /// resource. A `Passive` interruption is system-suppressed (A1: "none
    /// when the system suppresses the notification"); `system` keeps the
    /// default; a named file requires the file to exist in `~/Library/Sounds`
    /// or the app bundle — a missing file posts silently (INV-15), never
    /// falling back to the default sound.
    private static func notificationSound(for delivery: NotificationDelivery) -> UNNotificationSound? {
        switch delivery.interruption {
        case .passive:
            return nil
        default:
            break
        }
        switch delivery.sound {
        case .system:
            return .default
        case .silent:
            return nil
        case .named(let name):
            let soundsDir = FileManager.default
                .urls(for: .libraryDirectory, in: .userDomainMask).first?
                .appendingPathComponent("Sounds")
            let inLibrary = soundsDir.map {
                FileManager.default.fileExists(atPath: $0.appendingPathComponent(name).path)
            } ?? false
            let inBundle = Bundle.main.url(forResource: name as NSString, withExtension: nil) != nil
            guard inLibrary || inBundle else { return nil }
            return UNNotificationSound(named: UNNotificationSoundName(name as NSString))
        }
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
        // M114 T1/A2 (`docs/milestones/M114.md`): the daemon-resolved sound
        // — the one sound decision stamped on the payload. A `Passive`
        // interruption is system-suppressed (A1), so it never sounds.
        content.sound = Self.notificationSound(for: delivery)
        content.categoryIdentifier = "cb-agent-alert"
        // M115 T2 (`docs/milestones/M115.md`): the stamped summary argument
        // — the grouped stack renders the per-notification kind label under
        // the session thread.
        if let summary = delivery.summary_argument, !summary.isEmpty {
            content.summaryArgument = summary
        }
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
        // M115 T1: the daemon-stamped `(session, turn, kind)` identifier
        // wins — a re-notify under the same identifier updates the banner
        // in place (A2). Payloads predating the field keep the per-tab id.
        let identifier = delivery.identifier?.isEmpty == false
            ? delivery.identifier!
            : "cb-\(delivery.repo_name.replacingOccurrences(of: " ", with: "-"))-\(delivery.browser)-\(delivery.window_id)-\(delivery.tab_id)"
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
            let actionsJSON = (userInfo["actions_json"] as? String).flatMap {
                $0.data(using: .utf8).flatMap { try? JSONDecoder().decode([NotificationActionView].self, from: $0) }
            } ?? []
            await NotificationActionRouter.route(
                actionId: actionId, browser: browser, windowId: windowId,
                tabId: tabId, repoName: repoName, actions: actionsJSON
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

    /// M113 T3: the last action failure surfaces as an honest toast (the
    /// cockpit banner) instead of being swallowed.
    static var lastActionError: String?

    static func route(
        actionId: String, browser: String, windowId: Int64, tabId: Int64,
        repoName: String, actions: [NotificationActionView] = []
    ) async {
        // M113 T1: the stamped action set is the routing table; the legacy
        // ids keep the pre-M113 behavior for payloads without actions.
        for view in actions where view.action.identifier == actionId {
            await route(view.action, repoName: repoName)
            return
        }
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

    /// Routes one semantic action through the protocol seam it maps to
    /// (M113 T1): focus → `tab.focus`, mute → `repo.mute` (the carried
    /// duration), snooze → `repo.snooze`, diff → `repo.open`, PR/run → the
    /// https-guarded deep link, apply → the confirmed `artifact.apply` flow.
    private static func route(_ action: NotificationAction, repoName: String) async {
        do {
            switch action {
            case .focus:
                break // the default-button path already raises the tab
            case .mute(let duration_ms):
                _ = try await client?.muteRepo(name: repoName, durationMs: duration_ms)
            case .snooze(let preset):
                _ = try await client?.snoozeRepo(name: repoName, preset: preset)
            case .openDiff:
                _ = try await client?.openRepo(path: repoName)
            case .openPr(let url), .openRun(let url):
                openGuardedURL(url)
            case .applyArtifact(let artifact_id):
                // The risky action rides the confirmed apply flow (INV-12):
                // the session detail's preview → dry-run → explicit confirm.
                await presentConfirmedApply(artifactId: artifact_id)
            }
            lastActionError = nil
        } catch {
            // M113 T3: stale notifications fail gracefully — the coded
            // E4006 (or any daemon rejection) becomes an honest toast.
            lastActionError = error.localizedDescription
        }
    }

    private static func openGuardedURL(_ url: String) {
        guard url.lowercased().hasPrefix("https://"), let href = URL(string: url) else {
            lastActionError = NSLocalizedString(
                "The notification's link is unavailable", comment: "notification action")
            return
        }
        NSWorkspace.shared.open(href)
    }

    private static func presentConfirmedApply(artifactId: String) async {
        // The confirmation surface is the app's artifact preview flow; the
        // action only deep-links into it (never applies directly).
        await NotificationCenter.default.post(
            name: Notification.Name("cb.present.apply"), object: nil,
            userInfo: ["artifact_id": artifactId]
        )
    }
}
