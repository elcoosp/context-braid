// M91 T1/T4 (`docs/milestones/M91.md`) — the `BraidLaunch` login-item
// tests. The registrar is the injected fake (M2/M24 discipline: the real
// `SMAppService` path is compiled by the CI macOS leg via
// `SMAppServiceRegistrar`, never driven in tests — registration opens a
// system approval dialog).

import XCTest

@testable import BraidLaunch

/// A deterministic registrar the service drives; every system touch is
/// recorded so the tests pin the exact call sequences.
private final class FakeRegistrar: LoginItemRegistrar, @unchecked Sendable {
    enum Outcome {
        case succeed
        case fail(String)
    }

    private let lock = NSLock()
    private var state: LoginItemState
    private var registerOutcome: Outcome = .succeed
    private var unregisterOutcome: Outcome = .succeed
    private(set) var registerCalls = 0
    private(set) var unregisterCalls = 0
    private(set) var statusCalls = 0

    init(initial: LoginItemState = .notRegistered) {
        state = initial
    }

    func failNextRegister(_ reason: String) {
        lock.lock()
        defer { lock.unlock() }
        registerOutcome = .fail(reason)
    }

    func failNextUnregister(_ reason: String) {
        lock.lock()
        defer { lock.unlock() }
        unregisterOutcome = .fail(reason)
    }

    func register() throws {
        lock.lock()
        defer { lock.unlock() }
        registerCalls += 1
        switch registerOutcome {
        case .succeed:
            state = .requiresApproval
        case .fail(let reason):
            throw NSError(
                domain: "BraidLaunchTests", code: 1,
                userInfo: [NSLocalizedDescriptionKey: reason]
            )
        }
    }

    func unregister() throws {
        lock.lock()
        defer { lock.unlock() }
        unregisterCalls += 1
        switch unregisterOutcome {
        case .succeed:
            state = .notRegistered
        case .fail(let reason):
            throw NSError(
                domain: "BraidLaunchTests", code: 2,
                userInfo: [NSLocalizedDescriptionKey: reason]
            )
        }
    }

    func status() throws -> LoginItemState {
        lock.lock()
        defer { lock.unlock() }
        statusCalls += 1
        return state
    }
}

/// M91 T4 — "Launch at login" toggles through the registrar; the state
/// after a fresh registration is `.requiresApproval` (A1: the system asks
/// the user to approve the new background item — the UI surfaces the
/// guidance, never guesses enabled).
final class LoginItemServiceTests: XCTestCase {
    func testEnableCallsRegisterAndReportsApprovalState() throws {
        let fake = FakeRegistrar()
        let service = LoginItemService(registrar: fake)

        XCTAssertEqual(try service.state(), .notRegistered)
        try service.enable()

        XCTAssertEqual(fake.registerCalls, 1)
        XCTAssertEqual(try service.state(), .requiresApproval)
    }

    func testDisableCallsUnregisterAndClearsTheState() throws {
        let fake = FakeRegistrar(initial: .enabled)
        let service = LoginItemService(registrar: fake)

        try service.disable()

        XCTAssertEqual(fake.unregisterCalls, 1)
        XCTAssertEqual(try service.state(), .notRegistered)
    }

    func testRegistrationFailurePropagatesInsteadOfGuessing() throws {
        let fake = FakeRegistrar()
        fake.failNextRegister("bundle is not signed")
        let service = LoginItemService(registrar: fake)

        XCTAssertThrowsError(try service.enable()) { error in
            XCTAssertEqual(
                (error as NSError).localizedDescription, "bundle is not signed"
            )
        }
        XCTAssertEqual(fake.registerCalls, 1)
        // The failed registration leaves the honest pre-existing state.
        XCTAssertEqual(try service.state(), .notRegistered)
    }

    func testUnregisterFailurePropagates() throws {
        let fake = FakeRegistrar(initial: .enabled)
        fake.failNextUnregister("nothing registered")
        let service = LoginItemService(registrar: fake)

        XCTAssertThrowsError(try service.disable()) { error in
            XCTAssertEqual(
                (error as NSError).localizedDescription, "nothing registered"
            )
        }
    }

    /// M91 T1 A1 — "handle approval states with UI guidance": every state
    /// maps to non-empty guidance, and the approval state names the System
    /// Settings pane the user must visit.
    func testGuidanceCoversEveryState() {
        let service = LoginItemService(registrar: FakeRegistrar())
        let all: [LoginItemState] = [
            .enabled, .requiresApproval, .notRegistered, .notFound,
        ]
        for state in all {
            let text = service.guidance(for: state)
            XCTAssertFalse(text.isEmpty, "guidance missing for \(state)")
        }
        XCTAssertTrue(
            service.guidance(for: .requiresApproval).contains("Login Items"),
            "the approval guidance must point at System Settings → Login Items"
        )
    }

    /// The authorization-state mapping is total (the `@unknown default`
    /// collapses onto `.notRegistered`, never a crash on future SDKs).
    func testAuthorizationMappingIsTotal() {
        XCTAssertEqual(LoginItemService.map(.enabled), .enabled)
        XCTAssertEqual(LoginItemService.map(.requiresApproval), .requiresApproval)
        XCTAssertEqual(LoginItemService.map(.notRegistered), .notRegistered)
        XCTAssertEqual(LoginItemService.map(.notFound), .notFound)
    }

    /// M91 T1 — the plist name is the installer's constant; the Rust side
    /// pins the same value (`installer::login_item::AGENT_PLIST_NAME`) and
    /// the acceptance test embeds the file under `Contents/Library/
    /// LaunchAgents/`. The name lives in exactly one Swift constant.
    func testPlistNameMatchesTheInstallerConstant() {
        XCTAssertEqual(LoginItemService.defaultPlistName, "com.contextbraid.daemon.plist")
        XCTAssertEqual(SMAppServiceRegistrar().plistName, LoginItemService.defaultPlistName)
    }
}
