// `ContextBraidApp.swift` — the native app's SwiftUI lifecycle entry
// (M90 T1, `docs/milestones/M90.md`: "Scaffold `apps/ContextBraid`
// (SwiftUI lifecycle, LSUIElement agent app)").
//
// ADR 0020 (docs/adr/0020-native-app-architecture.md): the app is a pure
// protocol v2 client of the daemon — it renders daemon state and sends
// actions; it never owns session truth, git logic or policy, and holds no
// TCC grant of its own (INV-09).
//
// M92 (`docs/milestones/M92.md`) adds the menu bar: the app's own
// `MenuBarExtra` driven by its own client session (many front-ends, one
// brain — the menu bar is a client like the cockpit, the CLI and
// Raycast), plus the `Settings…` scene the menu entry opens.
//
// M93 (`docs/milestones/M93.md`) replaces the scaffold's debug view with
// the real cockpit window: the keyboard-first outline over the folded
// dashboard subscription, started at launch so opening shows the
// already-cached data (A1). The M90 debug dashboard stays reachable as
// its own window (the cockpit's "Debug Dashboard" button).
//
// M94 (`docs/milestones/M94.md`) adds the command palette: the built-in
// fuzzy switcher across repos, sessions, artifacts and actions for users
// without Raycast (and a faster path for those with it), started at
// launch like the cockpit so it opens onto already-ranked recents.
//
// M95 (`docs/milestones/M95.md`) adds the session detail window: the
// timeline/cards/artifact view over one M72 session, driven by its own
// client session and opened by the T3 deep link
// `braid://session/<id>` (the session route; M99 owns the full scheme).
//
// M96 (`docs/milestones/M96.md`) replaces the M92 settings placeholder
// with the real settings window: the pane sidebar over the daemon's
// `config.describe` layered answer (its own client session, started on
// open) plus the pause gate and the login item the M91/M92 seams own.
//
// M99 (`docs/milestones/M99.md`) owns the full scheme: one
// `BraidURLAction.parse` entry point routes every `braid://` action
// through the `URLActionRouter` (focus/open/mute/jump/cycle/artifact
// ride the daemon seams; the session route opens the M95 window), and
// T1's confirmation gate stands in front of the state-changing routes
// — a URL is untrusted input, so `open`/`mute`/`artifact` always ask
// first. The T2 App Intents live in `BraidIntents.swift`.

import BraidClient
import BraidUI
import AppKit
import Combine
import SwiftUI

@main
struct ContextBraidApp: App {
    @StateObject private var cockpit: CockpitViewModel
    @StateObject private var palette: PaletteViewModel
    @StateObject private var model: DashboardViewModel
    @StateObject private var menuBar: MenuBarViewModel
    @StateObject private var sessionDetail: SessionDetailViewModel
    @StateObject private var artifactInbox = ArtifactInboxViewModel(
        client: BraidClient(transport: PosixSocketTransport()),
        listPage: { [] }  // the catalogue rides `start()` over the shared verbs; the app client is injected in App.init
    )
    @StateObject private var settings: SettingsViewModel
    @StateObject private var permissions: PermissionsViewModel
    // M98: the global-hotkey pipeline — its own client session started
    // with the menu bar's (hotkeys are a launch-time surface: the
    // bindings ride the daemon's `shortcuts.describe` answer and apply to
    // the Carbon registration the service owns; every pane save
    // re-applies through the state subscription below).
    @StateObject private var hotKeys: HotKeyViewModel
    // M100 T1: the Spotlight donation pipeline — its own client session
    // started at launch (donations track the daemon live; the diff engine
    // donates titles/metadata only and wipes exactly once when the
    // daemon-owned gate is off, A2).
    @StateObject private var spotlight: SpotlightViewModel
    @StateObject private var whatsStored: WhatsStoredViewModel
    // M118 T1 (`docs/milestones/M118.md`): the widget snapshot
    // publisher — the app-side half of the widgets seam (ADR 0020: the
    // app publishes the App Group snapshot cache the timelines read).
    // Its own client session folds the dashboard + inbox on every
    // update and reloads the timelines (A1's 15 s path).
    @StateObject private var widgetPublisher = WidgetSnapshotPublisher()
    // M119 T1 (`docs/milestones/M119.md`): the onboarding flow — its own
    // client session over the same socket (many front-ends, one brain).
    // `-braid-demo` (or the `braid-demo` default) swaps in the staged
    // fake, so the flow is explorable before a daemon session exists —
    // explicit demo data, never a silent stand-in (INV-15).
    @StateObject private var onboarding: OnboardingViewModel
    @State private var hotKeyService: HotKeyService?
    @State private var hotKeyBindingsSubscription: AnyCancellable?
    // M99 T1: the URL router (created lazily, like the hotkey service —
    // it needs the `openWindow` environment value, which is only
    // available after the scene graph exists) and the pending
    // state-changing action the confirmation dialog fronts.
    @State private var urlRouter: URLActionRouter?
    @State private var pendingURLAction: BraidURLAction?
    @State private var showsURLConfirmation = false
    private let actionClient: BraidClient
    // M111 T1: the delivery service holds its own client session (strong
    // reference kept for the app's lifetime — the pump task stops with it).
    private var notificationDelivery: NotificationDeliveryService?
    @Environment(\.openWindow) private var openWindow

    init() {
        // M128 T1: the launch anchor — the earliest app-controlled code.
        // The perf suite reads the recorded window back for the
        // `app_cold_launch_ms` budget (the report documents the basis:
        // `App.init` → menu-bar startup task complete).
        BraidLaunchMetrics.markLaunchStart()
        // The real client: the daemon's run-dir socket (M0 H-003), the
        // `app` role (M9 role-scoped capabilities), the workspace version.
        // The cockpit runs its own session like the menu bar (many
        // front-ends, one brain), and subscribes at launch so the window
        // opens onto already-folded data (M93 A1's cached open; `start`
        // is idempotent, so a re-open is harmless).
        let cockpit = CockpitViewModel(client: BraidClient(transport: PosixSocketTransport()))
        _cockpit = StateObject(wrappedValue: cockpit)
        Task { @MainActor in
            await cockpit.start(
                clientVersion: Self.clientVersion,
                socketPath: BraidClient.defaultSocketPath()
            )
        }
        // M94: the palette runs its own session too and starts at launch
        // so opening shows the already-ranked recents (the cockpit's
        // cached-open rule).
        let palette = PaletteViewModel(client: BraidClient(transport: PosixSocketTransport()))
        _palette = StateObject(wrappedValue: palette)
        Task { @MainActor in
            await palette.start(
                clientVersion: Self.clientVersion,
                socketPath: BraidClient.defaultSocketPath()
            )
        }
        // M95: the session detail runs its own session and starts at
        // launch so the deep link opens onto already-folded data (the
        // cached-open rule); the window's `.task` may call again
        // harmlessly.
        let sessionDetail = SessionDetailViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        )
        _sessionDetail = StateObject(wrappedValue: sessionDetail)
        // The M90 debug dashboard keeps its own client; its window starts
        // on open (it is a diagnostic surface, not the daily driver).
        let client = BraidClient(transport: PosixSocketTransport())
        _model = StateObject(wrappedValue: DashboardViewModel(client: client))
        // The menu bar runs its own session so the icon stays live even
        // when the cockpit window is closed (M92 T3).
        _menuBar = StateObject(wrappedValue: MenuBarViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        ))
        // M96: the settings window runs its own session too and starts on
        // open (a settings read is not worth a launch-time session; the
        // `.task` reconnects harmlessly on every open).
        _settings = StateObject(wrappedValue: SettingsViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        ))
        // M97: the permissions center runs its own session and starts on
        // open (like the settings window — a probe read is not worth a
        // launch-time session, and T3 forbids anything prompt-adjacent at
        // launch anyway).
        _permissions = StateObject(wrappedValue: PermissionsViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        ))
        // M98: the shortcuts pane's pipeline (started with the menu bar —
        // the launch-time registration source) plus the app's own client
        // for the two daemon-side actions the hotkeys trigger (the
        // cycle-project / jump-alert v1 lines, the exact messages the
        // Raycast verbs send).
        _hotKeys = StateObject(wrappedValue: HotKeyViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        ))
        // M100 T1: the donation engine runs over the real CoreSpotlight
        // index (`CoreSpotlightIndexer` — the real seam the M91
        // `SMAppServiceRegistrar` idiom wraps), driven by its own session
        // so a closed cockpit window never stalls the diff.
        _spotlight = StateObject(wrappedValue: SpotlightViewModel(
            client: BraidClient(transport: PosixSocketTransport()),
            engine: SpotlightIndexer(index: CoreSpotlightIndexer())
        ))
        // M163 (`docs/milestones/M163.md`): the Privacy pane's "What's
        // stored" pipeline — its own session, same convention as the
        // Spotlight engine above.
        _whatsStored = StateObject(wrappedValue: WhatsStoredViewModel(
            client: BraidClient(transport: PosixSocketTransport())
        ))
        actionClient = BraidClient(transport: PosixSocketTransport())
        // M119 T1: the onboarding model rides the real socket client with
        // the UserDefaults progress store (T3's resume), or the staged
        // fake under demo mode (T2).
        _onboarding = StateObject(wrappedValue: Self.demoMode
            ? OnboardingViewModel.demo()
            : OnboardingViewModel(
                client: BraidClient(transport: PosixSocketTransport()),
                store: UserDefaultsOnboardingStore()
            ))
        // M111 T1 (`docs/milestones/M111.md`): the argv one-shot route runs
        // before any UI lifecycle — launched with `notify-agent <json>` the
        // app posts that alert and exits (the headless fallback the daemon
        // uses when no app connection is subscribed), never becoming a UI
        // process.
        NotificationDeliveryService.runOneShotIfLaunchedAsAgent()
        // The click router rides the app's action client (the same client
        // the hotkey actions use — one session per launch surface).
        NotificationActionRouter.client = actionClient
        // The M111 delivery service runs its own client session started at
        // launch: while the app runs, the daemon routes every alert through
        // `notify.deliver` and the helper fallback stays quiet.
        let notifications = NotificationDeliveryService(
            client: BraidClient(transport: PosixSocketTransport())
        )
        notificationDelivery = notifications
        Task { @MainActor in
            notifications.start(
                clientVersion: Self.clientVersion,
                socketPath: BraidClient.defaultSocketPath()
            )
        }
        // M117 T1: the Dock badge mirrors the menu bar model's inbox count
        // (the app-lifetime observer above starts once, here).
        installDockBadgeMirror()
    }

    var body: some Scene {
        // M93 T1–T4: the cockpit window the menu bar's "Open Cockpit"
        // activates — search, filters, the grouped outline and the
        // keyboard map ride the live subscription. The M119 first-run
        // gate wraps it: a fresh install opens the onboarding window
        // once; an in-progress or completed setup never re-triggers it.
        WindowGroup("ContextBraid", id: Self.cockpitWindowID) {
            FirstRunGate(model: onboarding) {
                CockpitView(model: cockpit)
            }
                // M99 T1: the full scheme's entry point — every
                // `braid://` action parses through `BraidURLAction.parse`
                // (the M95 session route and the M96 settings route ride
                // their own grammars unchanged), read-only routes execute
                // at once and the state-changing routes land behind the
                // T1 confirmation dialog (a URL is untrusted input).
                .onOpenURL { url in
                    handleBraidURL(url)
                }
                // M99 T1: the confirmation gate for the state-changing
                // URL routes (open/mute/artifact). The dialog rides the
                // cockpit window, so the handler opens it first.
                .confirmationDialog(
                    pendingURLAction.map { Self.confirmationTitle(for: $0) } ?? "",
                    isPresented: $showsURLConfirmation,
                    titleVisibility: .visible
                ) {
                    Button(Self.confirmAllowTitle) {
                        if let action = pendingURLAction {
                            performURLAction(action)
                        }
                        pendingURLAction = nil
                    }
                    Button(Self.confirmCancelTitle, role: .cancel) {
                        pendingURLAction = nil
                    }
                } message: {
                    Text(Self.confirmationMessage(for: pendingURLAction))
                }
        }
        .windowStyle(.hiddenTitleBar)

        // M94 T1–T4: the command palette window the menu bar's "Open
        // Palette" activates — the fuzzy switcher with the frecency
        // recents and the quick toggle.
        WindowGroup("Command Palette", id: Self.paletteWindowID) {
            PaletteView(model: palette)
        }
        .windowStyle(.hiddenTitleBar)

        // M95 T1–T3: the session detail window the deep link opens —
        // timeline, cards, artifacts and the T2 actions.
        WindowGroup("Artifacts", id: Self.artifactInboxWindowID) {
            ArtifactInboxView(model: artifactInbox)
                .task { await artifactInbox.start() }
        }
        .windowStyle(.hiddenTitleBar)
        WindowGroup("Session Detail", id: Self.sessionDetailWindowID) {
            SessionDetailView(model: sessionDetail)
                .task {
                    await sessionDetail.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                }
        }
        .windowStyle(.hiddenTitleBar)

        // M90 A1: the debug dashboard window (the scaffold's honest
        // connection proof), now opened from the cockpit's detail pane.
        WindowGroup("Debug Dashboard", id: Self.debugWindowID) {
            RootView(model: model)
                .task {
                    await model.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                }
        }
        .windowStyle(.hiddenTitleBar)

        // M97: the permissions center — one place that explains, requests
        // and verifies every system permission and what degrades without
        // it. Its own client session, started on open; the A1 on-return
        // re-check rides the view's activation hook.
        WindowGroup("Permissions", id: Self.permissionsWindowID) {
            PermissionsView(model: permissions)
        }
        .windowStyle(.hiddenTitleBar)

        // M119 T1: the onboarding flow — the first-run experience the
        // cockpit gate opens and the Settings window's "Run setup again…"
        // re-opens. Its own client session, started on open like the
        // settings window (a first-run read is not worth a launch-time
        // session).
        WindowGroup("Onboarding", id: Self.onboardingWindowID) {
            OnboardingView(model: onboarding)
        }
        .windowStyle(.hiddenTitleBar)

        // M92 T1/T2: the live menu bar item — icon states, badge and the
        // quick-action popover, fed by the folded dashboard subscription.
        MenuBarExtra {
            MenuBarView(model: menuBar)
                .task {
                    await menuBar.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                    // M98: the menu bar is the launch-time surface, so
                    // the hotkey registration rides its startup task —
                    // the describe answer applies to the Carbon service
                    // and the state subscription re-applies after every
                    // Shortcuts-pane save (the read-back lands here).
                    await installHotKeys()
                    // M100 T1: the donation pipeline is a launch-time
                    // surface too — the menu bar's startup task is the
                    // one place a launch session is already expected.
                    await spotlight.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                    // M118 T1: the snapshot publisher is a launch-time
                    // surface too — its own session rides this task like
                    // the Spotlight donation pipeline's.
                    await widgetPublisher.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                    // M128 T1: the launch-time surfaces are live — the
                    // menu bar session, the hotkeys, the Spotlight
                    // donations and the widget publisher all started;
                    // this is the app's "usable" marker, the window the
                    // `app_cold_launch_ms` budget measures.
                    BraidLaunchMetrics.markUsable()
                }
        } label: {
            Image(systemName: menuBar.state.iconState.symbolName)
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(menuBar.state.iconState.tint)
                .accessibilityLabel(menuBar.state.accessibilityLabel)
        }
        .menuBarExtraStyle(.window)
        // M117 T1: the menu-bar badge carries the attention-inbox pending
        // count (the `inbox.changed` push keeps it fresh) when the queue
        // holds anything, falling back to the dashboard attention badge
        // (the M92 semantics) while the inbox surfaces never render an
        // empty badge.
        .badge(Self.menuBarBadge(dashboard: menuBar.state.badgeCount, inbox: menuBar.inboxCount))

        // M92 T2 opened this scene; M96 owns the full settings window —
        // the pane sidebar over the daemon's `config.describe` answer plus
        // the pause gate (the menu bar model's seam) and the login item.
        Settings {
            SettingsView(model: settings, menuBar: menuBar, shortcuts: hotKeys, spotlight: spotlight, whatsStored: whatsStored)
                .task {
                    await settings.start(
                        clientVersion: Self.clientVersion,
                        socketPath: BraidClient.defaultSocketPath()
                    )
                }
                // M96 slice 3 (T3: "deep link to panes"): the settings
                // route (`braid://settings/<pane>`) opens the window on
                // the parsed pane — the settings route only; M99 owns the
                // rest of the scheme. Unknown hosts and panes are ignored
                // (never a guessed route, INV-15).
                .onOpenURL { url in
                    guard case let .settings(pane) = SettingsDeepLink.parse(url.absoluteString)
                    else {
                        return
                    }
                    settings.pane = pane
                }
        }
    }

    /// The cockpit window id the menu bar's "Open Cockpit" activates.
    static let cockpitWindowID = "cockpit"

    /// M117 T1 (`docs/milestones/M117.md`): the menu-bar badge number —
    /// the attention-inbox pending count when the queue holds anything,
    /// else the dashboard attention badge (the M92 semantics). Zero never
    /// renders (an empty badge is noise, INV-15).
    static func menuBarBadge(dashboard: Int, inbox: UInt64) -> Int {
        inbox > 0 ? Int(clamping: inbox) : dashboard
    }

    /// M117 T1: the Dock badge rides the same inbox count — the app task
    /// observes the published count for the app's lifetime and mirrors it
    /// onto the Dock tile (`nil` clears it at zero). The menu bar model's
    /// subscription is the single source; the badge adds no poll of its
    /// own (INV-16).
    private func installDockBadgeMirror() {
        Task { @MainActor in
            for await _ in menuBar.$inboxCount.values {
                let count = menuBar.inboxCount
                NSApplication.shared.dockTile.badgeLabel = count > 0 ? "\(count)" : nil
            }
        }
    }

    /// The M94 command palette's window id (opened from the menu bar).
    static let paletteWindowID = "palette"

    /// The M90 debug dashboard's window id (opened from the cockpit).
    static let debugWindowID = "debug"

    /// The M95 session detail's window id (opened by the deep link).
    static let sessionDetailWindowID = "session-detail"
    static let artifactInboxWindowID = "artifact-inbox"

    /// The M97 permissions center's window id (opened from the settings
    /// Privacy pane).
    static let permissionsWindowID = "permissions"

    /// The M119 onboarding flow's window id (the first-run gate opens it;
    /// Settings → General's "Run setup again…" re-opens it).
    static let onboardingWindowID = "onboarding"

    /// M119 T2: demo mode is explicit — the launch argument
    /// (`-braid-demo`) or the schema default (`braid-demo` in the user
    /// defaults domain) selects the staged fake for the onboarding flow.
    static let demoMode = ProcessInfo.processInfo.arguments.contains("-braid-demo")
        || UserDefaults.standard.bool(forKey: "braid-demo")

    // MARK: - URL scheme (M99 T1, `docs/milestones/M99.md`)

    /// The M99 entry point: parse strictly (unknown hosts and malformed
    /// targets never route — INV-15), leave the settings route to the
    /// M96 handler on the Settings scene, and put the confirmation gate
    /// in front of every state-changing route (T1: a `braid://` URL can
    /// arrive from any web page, so `open`/`mute`/`artifact` always ask).
    private func handleBraidURL(_ url: URL) {
        guard let action = BraidURLAction.parse(url.absoluteString) else {
            return
        }
        if case .settings = action { return } // the M96 handler's route
        guard action.requiresConfirmation else {
            performURLAction(action)
            return
        }
        // The dialog rides the cockpit window: bring it up first, then
        // ask. A cancelled dialog performs nothing (INV-12).
        openWindow(id: Self.cockpitWindowID)
        pendingURLAction = action
        showsURLConfirmation = true
    }

    /// Executes one confirmed (or confirmation-free) URL action through
    /// the router.
    private func performURLAction(_ action: BraidURLAction) {
        let router = urlRouter ?? installURLRouter()
        Task { @MainActor in
            await router.run(action, socketPath: BraidClient.defaultSocketPath())
        }
    }

    /// Creates the router once and wires the window handlers (the
    /// `HotKeyService` idiom).
    @discardableResult
    private func installURLRouter() -> URLActionRouter {
        let router = URLActionRouter()
        router.openWindowHandler = { [openWindow] id in
            openWindow(id: id)
        }
        router.sessionDetailHandler = { [sessionDetail] id in
            sessionDetail.sessionId = id
        }
        urlRouter = router
        return router
    }

    /// The T1 confirmation copy per state-changing route (the catalog's
    /// keys — never a hard-coded language, INV-07).
    private static func confirmationTitle(for action: BraidURLAction) -> String {
        switch action {
        case .openRepo: String(localized: "Open this repository in your editor?")
        case .muteRepo: String(localized: "Mute notifications for this repository?")
        case .artifact: String(localized: "Open the repository this artifact was captured from?")
        default: String(localized: "Allow this action?")
        }
    }

    private static func confirmationMessage(for action: BraidURLAction?) -> String {
        guard let action else { return "" }
        switch action {
        case let .openRepo(path):
            return String(localized: "A web page asked ContextBraid to open a repository.")
                + "\n\(path)"
        case let .muteRepo(name):
            return String(localized: "A web page asked ContextBraid to mute a repository.")
                + "\n\(name)"
        case let .artifact(id):
            return String(localized: "A web page asked ContextBraid to open an artifact.")
                + "\n\(id)"
        default:
            return String(localized: "A web page asked ContextBraid to run an action.")
        }
    }

    private static let confirmAllowTitle = String(localized: "Allow")

    private static let confirmCancelTitle = String(localized: "Cancel")

    /// The version the app hands `start` (M23 handshake identity).
    static let clientVersion = "0.5.0-beta.1"

    // MARK: - Global hotkeys (M98 T1, `docs/milestones/M98.md`)

    /// Creates the Carbon service once, starts the describe pipeline and
    /// subscribes to the state: every describe answer (the startup read
    /// and the read-backs the pane's saves trigger) re-applies the live
    /// binding set — unregister-then-register, no restart.
    private func installHotKeys() async {
        if hotKeyService == nil {
            let service = HotKeyService(actionClient: actionClient)
            service.openWindowHandler = { [openWindow] id in
                openWindow(id: id)
            }
            service.menuBar = menuBar
            hotKeyService = service
        }
        await hotKeys.start(
            clientVersion: Self.clientVersion,
            socketPath: BraidClient.defaultSocketPath()
        )
        hotKeyBindingsSubscription = hotKeys.$state.sink { [weak hotKeyService] state in
            hotKeyService?.apply(Self.bindings(from: state))
        }
        // The menu bar model the gate actions toggle through (the same
        // honest pause/mute toggles the `MenuBarExtra` renders).
        hotKeyService?.menuBar = menuBar
    }

    /// The live binding set from one describe answer: only actions the
    /// catalogue carries, only bindings the grammar parses — an unparsable
    /// entry is the daemon's problem line (the pane shows it), never a
    /// guessed registration (INV-15).
    private static func bindings(from state: HotKeyState) -> [HotKeyBinding] {
        state.rows.compactMap { row in
            guard let text = row.binding,
                  let accelerator = Accelerator.parse(text),
                  let action = HotKeyActionId.parse(row.id)
            else { return nil }
            return HotKeyBinding(action: action, accelerator: accelerator)
        }
    }

    /// What a fired hotkey does (T1's six actions, the app-side dispatch):
    /// the window actions open the M93/M94 windows through the handler the
    /// install step set; the daemon actions ride the app's own client (the
    /// exact v1 lines the Raycast verbs send); the gate actions ride the
    /// menu bar model's honest toggles.
    static func perform(
        _ action: HotKeyActionId,
        service: HotKeyService?,
        menuBar: MenuBarViewModel?
    ) {
        switch action {
        case .openCockpit:
            service?.openWindowHandler?("cockpit")
        case .openPalette:
            service?.openWindowHandler?("palette")
        case .cycleProject:
            Task {
                try? await service?.actionClient.cycleProject(
                    socketPath: BraidClient.defaultSocketPath())
            }
        case .jumpAlert:
            Task {
                try? await service?.actionClient.jumpToNextAlert(
                    socketPath: BraidClient.defaultSocketPath())
            }
        case .toggleMute:
            guard let first = menuBar?.state.workspaces.first else { return }
            Task {
                await menuBar?.setMuted(first.repo, muted: !first.muted)
            }
        case .pause:
            Task {
                await menuBar?.togglePause()
            }
        }
    }
}
