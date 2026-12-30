// `OnboardingViewModelTests.swift` — the M119 live pipeline over the M90
// T4 fake (`docs/milestones/M119.md`). The view model runs on the main
// actor against the scripted client: start issues ONLY the honest reads,
// the repo-root and notification-test steps ride their real protocol verbs
// (`repo.add`, `sound.preview`), every skip persists without any write,
// and demo mode explores the whole flow with staged fake data and no
// socket — T2's "Sample demo mode with fake data so the UI can be explored
// before sessions exist".

import BraidClient
import XCTest

@testable import BraidUI

@MainActor
final class OnboardingViewModelTests: XCTestCase {
    /// The capabilities answer the fake stages (M23 handshake, ok verdict).
    private func capabilities() -> SessionCapabilities {
        SessionCapabilities(
            compatibility: nil,
            daemon_version: "0.5.0-beta.1",
            events: [],
            features: [],
            heartbeat_ms: 15_000,
            max_frame: 4_194_304,
            protocol: "v2",
            server_time_ms: 1
        )
    }

    /// One describe answer with the fresh `[repos]` section (no roots yet —
    /// the onboarding's starting point).
    private func describe(roots: [String] = []) -> ConfigDescribeResult {
        ConfigDescribeResult(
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
            sections: [
                ConfigSectionProvenance(
                    layer: .default,
                    section: "repos",
                    value: .object([
                        "pinned": .array([]),
                        "roots": .array(roots.map { .string($0) }),
                    ])
                )
            ],
            system_path: nil,
            user_path: nil
        )
    }

    /// One catalogue answer: two Chromium-family browsers (one installed),
    /// Edge and Safari.
    private func catalogue() -> PlatformCatalogueResult {
        PlatformCatalogueResult(
            agents: [
                AgentCatalogEntry(adapter: nil, id: "claude-code", label: "Claude Code", raycast_only: false),
            ],
            browsers: [
                BrowserCatalogEntry(id: "brave", installed: true, label: "Brave"),
                BrowserCatalogEntry(id: "edge", installed: false, label: "Edge"),
                BrowserCatalogEntry(id: "safari", installed: true, label: "Safari"),
            ],
            terminals: []
        )
    }

    /// One probe answer (M97 wire shape): notifications granted.
    private func permissions() -> PermissionsDescribeResult {
        PermissionsDescribeResult(
            checked_at_ms: 5_000,
            permissions: [
                PermissionEntry(
                    deep_link: "x-apple.systempreferences:",
                    degrades: [],
                    guidance_key: "remedy.tcc.notifications",
                    kind: .notifications,
                    stale: false,
                    state: .granted,
                    why: "Notifications deliver the alerts."
                )
            ]
        )
    }

    /// T3/T1: start's request sequence is the session open plus the three
    /// honest reads the steps render from — no write, no prompt, no
    /// notification at launch (the M97 just-in-time policy).
    func testStartIssuesTheHonestReadOnlySequence() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe())
        fake.seed(catalogue: catalogue())
        fake.seed(permissions: permissions())
        let store = InMemoryOnboardingStore()
        let model = OnboardingViewModel(client: fake, store: store)

        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        XCTAssertEqual(
            fake.requests,
            ["session.open", "config.describe", "platforms.catalogue", "permissions.describe"],
            "start reads state; it never prompts and never notifies"
        )
        XCTAssertEqual(model.connection, .live)
        XCTAssertEqual(model.currentStep, .welcome, "a fresh flow starts at the welcome step")
        XCTAssertEqual(model.repoRoots, [], "the fresh describe answers no roots")
        XCTAssertEqual(model.browserRows.map(\.id), ["brave", "edge", "safari"])
        XCTAssertNil(model.lastError)
        XCTAssertNil(store.snapshot, "no progress is persisted before the user acts")
    }

    /// T1: the repo-roots step rides the real `repo.add` verb, re-reads
    /// the catalogue honestly and completes only on the daemon's answer.
    func testAddRepoRootRidesRepoAddAndCompletesTheStep() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe())
        fake.seed(catalogue: catalogue())
        fake.seed(permissions: permissions())
        fake.seed(repos: [
            RepoEntry(name: "demo", path: "/tmp/demo", pinned: true),
        ])
        fake.seed(repoAdd: RepoAddResult(repo_name: "demo", path: "/tmp/demo", pinned: true))
        let store = InMemoryOnboardingStore()
        let model = OnboardingViewModel(client: fake, store: store)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")
        model.complete(.welcome)

        await model.addRepoRoot(path: "/tmp/demo")

        XCTAssertEqual(
            fake.requests,
            [
                "session.open", "config.describe", "platforms.catalogue", "permissions.describe",
                "repo.add", "repo.list",
            ],
            "the pin writes once and the read-back is the fresh catalogue"
        )
        XCTAssertEqual(model.repos.map(\.name), ["demo"])
        XCTAssertEqual(model.state.record(for: .repoRoots)?.state, .completed)
        XCTAssertNotNil(store.snapshot, "progress persists for the resume")
        XCTAssertEqual(model.currentStep, .privacy, "the flow advances to the first pending step")
    }

    /// T1: the notification-test step rides the real `sound.preview` verb
    /// — the daemon delivers the preview banner through the production
    /// notifier, so the user hears exactly what the alert will sound like.
    func testTestNotificationRidesSoundPreview() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe())
        fake.seed(catalogue: catalogue())
        fake.seed(permissions: permissions())
        fake.seed(soundPreview: SoundPreviewResult(
            kind: "task_review",
            sound: .named("breeze")
        ))
        let store = InMemoryOnboardingStore()
        let model = OnboardingViewModel(client: fake, store: store)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        await model.testNotification()

        XCTAssertTrue(fake.requests.contains("sound.preview"), "the test rides the real verb")
        XCTAssertEqual(model.state.record(for: .notificationTest)?.state, .completed)
        XCTAssertNotNil(store.snapshot)
    }

    /// A2 ("Every step is skippable and re-enterable from Settings"):
    /// skipping persists progress and issues no daemon write — a skip is
    /// a local decision, never a config change.
    func testSkipPersistsWithoutAnyWrite() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe())
        fake.seed(catalogue: catalogue())
        fake.seed(permissions: permissions())
        let store = InMemoryOnboardingStore()
        let model = OnboardingViewModel(client: fake, store: store)
        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")
        let before = fake.requests

        model.skip(.browsers)

        XCTAssertEqual(fake.requests, before, "a skip is local — no round trip")
        XCTAssertEqual(model.state.record(for: .browsers)?.state, .skipped)
        XCTAssertEqual(store.snapshot?.records["browsers"]?.state, .skipped, "the skip persists")
    }

    /// T2 ("Sample demo mode with fake data so the UI can be explored
    /// before sessions exist"): the demo model stages the catalogue, the
    /// probe answer and the write answers so every step is explorable —
    /// and it never touches a socket.
    func testDemoModeExploresEveryStepWithoutASocket() async throws {
        let model = OnboardingViewModel.demo()
        XCTAssertTrue(model.isDemo, "demo mode is explicit, never silent")

        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        XCTAssertEqual(model.connection, .live)
        XCTAssertEqual(model.browserRows.map(\.id), ["brave", "chrome", "edge", "firefox", "safari"])
        XCTAssertEqual(model.cliAgents.map(\.id), ["claude-code", "codex-cli"])
        XCTAssertEqual(model.repoRoots, [], "the demo starts with no roots yet")

        await model.addRepoRoot(path: "/Users/demo/Projects/beam")
        XCTAssertTrue(
            model.state.record(for: .repoRoots)?.state == .completed,
            "the demo stages the add answer, so the step completes"
        )
        await model.testNotification()
        XCTAssertEqual(model.state.record(for: .notificationTest)?.state, .completed)
    }

    /// INV-15: a describe the daemon could not answer leaves the window
    /// honestly disconnected — the empty state plus the error, never a
    /// stale copy or a local guess.
    func testUnseededStartIsHonestlyFailed() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        let store = InMemoryOnboardingStore()
        let model = OnboardingViewModel(client: fake, store: store)

        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        XCTAssertEqual(model.connection, .failed(model.lastError ?? ""))
        XCTAssertEqual(model.currentStep, .welcome, "the flow stays honest and fresh")
        XCTAssertNotNil(model.lastError)
        XCTAssertNil(store.snapshot, "a failed start never persists progress")
    }

    /// T3 (resumable): a persisted snapshot restores mid-flow — the second
    /// launch lands on the first pending step with the records intact.
    func testResumeRestoresThePersistedProgress() async throws {
        let fake = BraidClientFake()
        fake.seed(capabilities: capabilities())
        fake.seed(describe: describe())
        fake.seed(catalogue: catalogue())
        fake.seed(permissions: permissions())
        let store = InMemoryOnboardingStore()
        var prior = OnboardingState.fresh
        prior.complete(.welcome)
        store.save(prior.snapshot)
        let model = OnboardingViewModel(client: fake, store: store)

        await model.start(clientVersion: "0.5.0-beta.1", socketPath: "/tmp/braid.sock")

        XCTAssertTrue(model.isResumed, "the window banners the resume honestly")
        XCTAssertEqual(model.currentStep, .privacy, "the flow resumes where it stopped")
        XCTAssertEqual(model.state.record(for: .welcome)?.state, .completed)
    }
}
