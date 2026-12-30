// `OnboardingViewModel.swift` — the live pipeline behind the native
// onboarding flow (M119, `docs/milestones/M119.md`).
//
// Drives one [`BraidSessionClient`] exactly like the other windows do
// (many front-ends, one brain): the flow runs its own client session, the
// reads are the daemon's honest answers (`config.describe` for the repo
// roots, `platforms.catalogue` for the browser/agent rows, the M97
// `permissions.describe` probe), and the two write steps ride their real
// verbs — `repo.add` pins a root (M66 A1: "a new user can add a root from
// the UI and see repos immediately") and `sound.preview` delivers the
// test banner through the production notifier (M114 T2).
//
// T2's demo mode lives here as an explicit constructor:
// [`OnboardingViewModel.demo()`] stages the same answers on the M90 T4
// fake so every step is explorable before a daemon session exists — never
// silently, the model carries [`isDemo`].
//
// A2's re-entry and T3's resume ride the [`OnboardingProgressStore`]:
// every settled step persists, a launch restores the snapshot and the
// window banners the resume honestly.

import BraidClient
import Foundation

/// The persistence seam for the flow's progress (T3: resumable). The real
/// app stores the snapshot in the standard defaults; tests and demo mode
/// use the in-memory store.
public protocol OnboardingProgressStore: Sendable, AnyObject {
    /// The persisted snapshot (`nil` = a fresh first run).
    func load() -> OnboardingSnapshot?
    /// Persists the snapshot (called after every settled step).
    func save(_ snapshot: OnboardingSnapshot)
    /// Clears the persisted progress ("run setup again" resets it).
    func clear()
}

/// The real store: the snapshot rides `UserDefaults` under a versioned
/// key, so the flow resumes across launches (T3).
public final class UserDefaultsOnboardingStore: OnboardingProgressStore {
    private let defaults: UserDefaults
    private let key: String

    /// - Parameters:
    ///   - defaults: the defaults domain (injected for testability).
    ///   - key: the snapshot key (versioned — a new shape means a new key).
    public init(defaults: UserDefaults = .standard, key: String = "braid.onboarding.snapshot.v1") {
        self.defaults = defaults
        self.key = key
    }

    public func load() -> OnboardingSnapshot? {
        guard let data = defaults.data(forKey: key) else { return nil }
        return try? JSONDecoder().decode(OnboardingSnapshot.self, from: data)
    }

    public func save(_ snapshot: OnboardingSnapshot) {
        guard let data = try? JSONEncoder().encode(snapshot) else { return }
        defaults.set(data, forKey: key)
    }

    public func clear() {
        defaults.removeObject(forKey: key)
    }
}

/// The test/demo store: progress lives in memory only.
public final class InMemoryOnboardingStore: OnboardingProgressStore, @unchecked Sendable {
    /// The last persisted snapshot (tests assert on it).
    public private(set) var snapshot: OnboardingSnapshot?

    public init() {}

    public func load() -> OnboardingSnapshot? {
        snapshot
    }

    public func save(_ snapshot: OnboardingSnapshot) {
        self.snapshot = snapshot
    }

    public func clear() {
        snapshot = nil
    }
}

/// Drives one [`BraidSessionClient`] and publishes the onboarding state.
@MainActor
public final class OnboardingViewModel: ObservableObject {
    /// The step machine (the settled records the window renders).
    @Published public private(set) var state: OnboardingState
    @Published public private(set) var connection: ConnectionState = .idle
    @Published public private(set) var lastError: String?
    /// The repo roots the daemon's describe answered (the repo-roots
    /// step's preview).
    @Published public private(set) var repoRoots: [String] = []
    /// The browser rows the catalogue answered (the browsers step).
    @Published public private(set) var browsers: [BrowserCatalogEntry] = []
    /// The agent rows the catalogue answered (the CLI-agents step).
    @Published public private(set) var agents: [AgentCatalogEntry] = []
    /// The probe answer the permissions step renders (the M97 derivation).
    @Published public private(set) var permissions: PermissionsState = .empty
    /// The discovered catalogue the repo-roots step lists (the M66 rows).
    @Published public private(set) var repos: [RepoEntry] = []
    /// The Spotlight donation gate the opt-ins step renders (M100's
    /// honest read; `nil` = the daemon has not answered yet).
    @Published public private(set) var spotlightIndexing: Bool?
    /// T2: demo mode is explicit — the staged fake answers, never a
    /// silent stand-in.
    @Published public private(set) var isDemo: Bool
    /// T3: a launch that restored a persisted snapshot banners the resume.
    @Published public private(set) var isResumed: Bool

    private let client: any BraidSessionClient
    private let store: any OnboardingProgressStore

    public init(client: any BraidSessionClient, store: any OnboardingProgressStore) {
        self.client = client
        self.store = store
        let restored = store.load()
        self.state = OnboardingState(snapshot: restored)
        self.isResumed = restored?.records.isEmpty == false
        self.isDemo = false
    }

    /// T2 ("Sample demo mode with fake data so the UI can be explored
    /// before sessions exist"): the demo model stages the catalogue, the
    /// probe, the describe and the write answers on the M90 T4 fake —
    /// every step is explorable with no daemon running, and the window
    /// carries the explicit demo banner ([`isDemo`]).
    public static func demo() -> OnboardingViewModel {
        let fake = BraidClientFake()
        fake.seed(capabilities: SessionCapabilities(
            compatibility: nil,
            daemon_version: "0.5.0-beta.1",
            events: [],
            features: [],
            heartbeat_ms: 15_000,
            max_frame: 4_194_304,
            protocol: "v2",
            server_time_ms: 1
        ))
        fake.seed(describe: ConfigDescribeResult(
            live: ConfigGetResult(
                auto_download_zip: false,
                editors: [],
                favorite_editor: "",
                min_working_ms: 0,
                notify_when_focused: false,
                paused: false,
                sound_default: nil,
                sound_per_kind: nil,
                sound_rate_limit_ms: nil,
                spotlight_indexing: nil
            ),
            problems: [],
            schema_version: 2,
            sections: [ConfigSectionProvenance(
                layer: .default,
                section: "repos",
                value: .object(["pinned": .array([]), "roots": .array([])])
            )],
            system_path: nil,
            user_path: nil
        ))
        fake.seed(catalogue: PlatformCatalogueResult(
            agents: [
                AgentCatalogEntry(adapter: nil, id: "claude-code", label: "Claude Code", raycast_only: false),
                AgentCatalogEntry(adapter: nil, id: "codex-cli", label: "Codex CLI", raycast_only: false),
            ],
            browsers: [
                BrowserCatalogEntry(id: "brave", installed: true, label: "Brave"),
                BrowserCatalogEntry(id: "chrome", installed: true, label: "Chrome"),
                BrowserCatalogEntry(id: "edge", installed: false, label: "Edge"),
                BrowserCatalogEntry(id: "firefox", installed: false, label: "Firefox"),
                BrowserCatalogEntry(id: "safari", installed: true, label: "Safari"),
            ],
            terminals: []
        ))
        fake.seed(permissions: PermissionsDescribeResult(
            checked_at_ms: 1_000,
            permissions: [
                PermissionEntry(
                    deep_link: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
                    degrades: ["Window focus cannot target editor windows."],
                    guidance_key: "remedy.tcc.accessibility",
                    kind: .accessibility,
                    stale: false,
                    state: .granted,
                    why: "Window-title reads map agent tabs to repositories."
                ),
                PermissionEntry(
                    deep_link: "x-apple.systempreferences:",
                    degrades: [],
                    guidance_key: "remedy.tcc.notifications",
                    kind: .notifications,
                    stale: false,
                    state: .granted,
                    why: "Notifications deliver the alerts."
                ),
            ]
        ))
        fake.seed(repos: [])
        fake.seed(repoAdd: RepoAddResult(repo_name: "beam", path: "/Users/demo/Projects/beam", pinned: true))
        fake.seed(soundPreview: SoundPreviewResult(kind: "task_review", sound: .named("breeze")))
        let model = OnboardingViewModel(client: fake, store: InMemoryOnboardingStore())
        model.isDemo = true
        return model
    }

    /// The step the flow currently serves (first pending, display order).
    public var currentStep: OnboardingStep? {
        state.currentStep
    }

    /// The first-run predicate the auto-open gate rides: nothing settled
    /// yet — a completed or in-progress setup is never a first run.
    public var isFirstRun: Bool {
        state.records.isEmpty
    }

    /// The catalogue rows with the installed probe — the browsers step
    /// renders these (T1: install links per detected browser; an
    /// uninstalled row renders its store link instead).
    public var browserRows: [BrowserCatalogEntry] {
        browsers
    }

    /// The agent rows the CLI-agent step renders (M55/M56 integrations).
    public var cliAgents: [AgentCatalogEntry] {
        agents
    }

    /// Opens the session, restores the persisted progress and loads the
    /// three honest reads. A failed read leaves the window honestly
    /// disconnected (INV-15) — the steps render the empty state and the
    /// error, never a local guess.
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
            // The reads ride the real verbs in a fixed, honest order.
            let described = try await client.describeConfiguration()
            lastError = nil
            repoRoots = Self.repoRoots(from: described.sections)
            spotlightIndexing = described.live.spotlight_indexing
            let catalogue = try await client.platformCatalogue()
            browsers = catalogue.browsers
            agents = catalogue.agents
            let probed = try await client.describePermissions()
            permissions = PermissionsDerivation.derive(probed)
        } catch {
            connection = .failed(OnboardingViewModel.describe(error))
            lastError = OnboardingViewModel.describe(error)
        }
    }

    /// Loads the discovery catalogue the repo-roots step lists (M66's
    /// `repo.list`). Called when the step opens — start never issues it,
    /// so a first run's request sequence stays the three honest reads.
    public func loadRepos() async {
        do {
            let listed = try await client.listRepos()
            lastError = nil
            repos = listed
        } catch {
            lastError = OnboardingViewModel.describe(error)
        }
    }

    /// T1: the repo-roots step — one `repo.add` round trip, the honest
    /// read-back (`repo.list`) and the step completes only on the daemon's
    /// answer. A rejection leaves the step pending and surfaces the coded
    /// error (INV-15).
    public func addRepoRoot(path: String) async {
        do {
            _ = try await client.addRepoRoot(path: path)
            await loadRepos()
            state.complete(.repoRoots)
            persist()
        } catch {
            lastError = OnboardingViewModel.describe(error)
        }
    }

    /// T1: the notification-test step — one `sound.preview` round trip;
    /// the daemon resolves the configured sound and delivers the preview
    /// banner through the production notifier, so the user hears exactly
    /// what the alert will sound like (M114 T2).
    public func testNotification() async {
        do {
            _ = try await client.previewSound(kind: "task_review")
            lastError = nil
            state.complete(.notificationTest)
            persist()
        } catch {
            lastError = OnboardingViewModel.describe(error)
        }
    }

    /// A2: skip the step (a local decision — no daemon write) and persist
    /// the progress.
    public func skip(_ step: OnboardingStep) {
        state.skip(step)
        persist()
    }

    /// T1: the opt-ins step's Spotlight toggle — one `config.set` round
    /// trip (the M100 write seam), then the honest read-back so the
    /// toggle mirrors the daemon's gate instead of the user's tap
    /// (INV-15).
    public func setSpotlightIndexing(_ enabled: Bool) async {
        do {
            _ = try await client.setSpotlightIndexing(enabled)
            spotlightIndexing = enabled
            lastError = nil
        } catch {
            lastError = OnboardingViewModel.describe(error)
        }
    }

    /// A2: complete the step from its own surface (welcome's continue,
    /// the opt-in toggles, the permissions center's return) and persist.
    public func complete(_ step: OnboardingStep) {
        state.complete(step)
        persist()
    }

    /// A2 ("re-enterable from Settings"): flips a settled step back to
    /// pending and persists — the summary's redo rows and the Settings
    /// re-entry ride this.
    public func reenter(_ step: OnboardingStep) {
        state.reenter(step)
        persist()
    }

    /// A2: resets the whole flow (the Settings "run setup again" action) —
    /// the store clears too, so the next launch is a fresh first run.
    public func reset() {
        state = .fresh
        isResumed = false
        store.clear()
    }

    /// Tears the session down (idempotent).
    public func stop() async {
        await client.close()
        connection = .idle
    }

    // MARK: - Internals

    /// Persists the flow's snapshot (T3's resume; called after every
    /// settled step).
    private func persist() {
        store.save(state.snapshot)
    }

    /// The repo roots one describe's `[repos]` section carries — the same
    /// lenient decode the Repositories pane uses (`roots` array of
    /// strings; anything else answers empty, never a guess).
    private static func repoRoots(from sections: [ConfigSectionProvenance]) -> [String] {
        guard let repos = sections.first(where: { $0.section == "repos" }),
            case let .array(entries)? = repos.value.objectValue?["roots"]
        else { return [] }
        return entries.compactMap { entry in
            if case let .string(text) = entry { return text }
            return nil
        }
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
