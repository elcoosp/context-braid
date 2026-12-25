// `FeedbackViewModel.swift` — the M126 feedback pipeline
// (`docs/milestones/M126.md`): the pane's flow over the doctor's real CLI
// edge and the local draft store.
//
// Daemon-independent by design: the doctor inspects the machine, not
// daemon state (M103's precedent), so the pane runs wherever the settings
// window renders — including with the daemon unreachable (A2: the draft
// saves on every change and restores on reopen). The submit action opens
// the prefilled issue in the user's browser (nothing is sent by
// ContextBraid itself, INV-08), gated by the local rate limiter (T3), and
// every state renders what actually happened — never a guess (INV-15).

import Foundation

/// The persisted draft envelope (A2): the draft, the rate-limit ledger
/// and the save time. Local JSON under `Application Support/ContextBraid`
/// (0700, INV-10).
public struct FeedbackStoredState: Equatable, Sendable, Codable {
    public var draft: FeedbackDraft
    public var ledger: [Date]
    public var savedAt: Date

    public init(draft: FeedbackDraft, ledger: [Date], savedAt: Date) {
        self.draft = draft
        self.ledger = ledger
        self.savedAt = savedAt
    }
}

/// The draft-store seam: the real [`FeedbackDraftFileStore`] persists
/// under the private Application Support directory; the tests script an
/// in-memory double (M24's rule).
public protocol FeedbackDraftStoring: Sendable {
    func save(_ state: FeedbackStoredState) throws
    func load() -> FeedbackStoredState?
}

/// The file-backed store: one bounded JSON file, atomic writes (the
/// reader never sees a torn file), bounded reads (INV-10/INV-13).
public struct FeedbackDraftFileStore: FeedbackDraftStoring {
    /// A larger file is hostile — the load answers nothing instead
    /// (INV-10).
    public static let maxFileBytes = 256 * 1024

    /// The `feedback-state.json` path.
    public let fileURL: URL

    /// Creates the store for `directory` (created when missing, 0700).
    /// `nil` when the private directory cannot exist — the caller falls
    /// back to the memory store and says so honestly.
    public init?(directory: URL, fileManager: FileManager = .default) {
        do {
            try fileManager.createDirectory(
                at: directory, withIntermediateDirectories: true
            )
            try fileManager.setAttributes(
                [.posixPermissions: 0o700], ofItemAtPath: directory.path
            )
        } catch {
            return nil
        }
        fileURL = directory.appendingPathComponent("feedback-state.json")
    }

    /// The private default directory
    /// (`Application Support/ContextBraid/feedback`), `nil` when the
    /// Application Support root is unavailable.
    public static func defaultDirectory(fileManager: FileManager = .default) -> URL? {
        guard
            let base = fileManager.urls(for: .applicationSupportDirectory, in: .userDomainMask)
                .first
        else { return nil }
        return base.appendingPathComponent("ContextBraid/feedback", isDirectory: true)
    }

    public func save(_ state: FeedbackStoredState) throws {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .millisecondsSince1970
        encoder.outputFormatting = [.sortedKeys]
        let data = try encoder.encode(state)
        try data.write(to: fileURL, options: .atomic)
    }

    public func load() -> FeedbackStoredState? {
        guard
            let data = try? Data(contentsOf: fileURL),
            data.count <= Self.maxFileBytes
        else { return nil }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .millisecondsSince1970
        return try? decoder.decode(FeedbackStoredState.self, from: data)
    }
}

/// The in-memory store: the tests' double and the honest fallback when
/// the private directory cannot exist (the pane keeps working; the
/// persistence note says so).
public final class FeedbackMemoryStore: FeedbackDraftStoring, @unchecked Sendable {
    private let lock = NSLock()
    private var state: FeedbackStoredState?

    public init() {}

    public func save(_ state: FeedbackStoredState) {
        lock.lock()
        self.state = state
        lock.unlock()
    }

    public func load() -> FeedbackStoredState? {
        lock.lock()
        defer { lock.unlock() }
        return state
    }
}

/// Opens the prefilled issue URL — the app wires `NSWorkspace`; the tests
/// record. ContextBraid itself never sends anything anywhere (INV-08).
public protocol FeedbackURLOpener: Sendable {
    func open(_ url: URL)
}

/// Drives the M126 feedback flow. `@MainActor` like the other panes'
/// pipelines; the doctor runs off the main thread through the runner's
/// continuation.
@MainActor
public final class FeedbackViewModel: ObservableObject {
    /// The doctor edge's honest states (INV-15: unavailable is rendered,
    /// never hidden or guessed).
    public enum DoctorState: Equatable, Sendable {
        case idle
        case loading
        case loaded(DoctorSummary)
        /// The spawn/parse failure detail, verbatim.
        case unavailable(String)
        /// No executable CLI was found.
        case cliMissing
    }

    /// The bundle edge's consent stages (T1: attached only after a
    /// preview and explicit consent — `written` happens only after the
    /// user picked a destination and the CLI confirmed the file).
    public enum BundleState: Equatable, Sendable {
        case idle
        case writing
        case written(String)
        case failed(String)
    }

    /// The pane's flow state.
    @Published public private(set) var draft: FeedbackDraft
    @Published public private(set) var doctor: DoctorState = .idle
    @Published public private(set) var bundle: BundleState = .idle
    /// The rate-limiter's block note (T3) — cleared on the next submit.
    @Published public private(set) var rateNote: String?
    /// The submit action's honest outcome note.
    @Published public private(set) var submissionNote: String?
    /// The draft persistence's honest note (A2) — set when a save fails
    /// or the fallback store is in use.
    @Published public private(set) var storageNote: String?

    private let runner: (any FeedbackDoctorRunning)?
    private let store: any FeedbackDraftStoring
    private let opener: any FeedbackURLOpener
    private let environment: FeedbackEnvironment
    private let now: @Sendable () -> Date
    private var limiter: FeedbackRateLimiter
    /// Set by a failed save, cleared by the next successful one — the
    /// production fallback note rides `storageNote` without the flag.
    private var saveFailed = false

    /// Builds the pipeline and restores the persisted draft + ledger
    /// (A2: the flow survives relaunches, offline included).
    public init(
        environment: FeedbackEnvironment,
        runner: (any FeedbackDoctorRunning)?,
        store: any FeedbackDraftStoring,
        opener: any FeedbackURLOpener,
        now: @escaping @Sendable () -> Date = { Date() },
        limiter: FeedbackRateLimiter = FeedbackRateLimiter()
    ) {
        self.environment = environment
        self.runner = runner
        self.store = store
        self.opener = opener
        self.now = now
        self.limiter = limiter
        if let stored = store.load() {
            draft = stored.draft
            self.limiter = FeedbackRateLimiter(
                limit: limiter.limit,
                windowSeconds: limiter.windowSeconds,
                submissions: stored.ledger
            )
        } else {
            draft = FeedbackDraft()
        }
    }

    /// The production pipeline: the located CLI (nil → `.cliMissing`
    /// honestly), the private file store (memory fallback with a note)
    /// and the opener the app target injects (`NSWorkspace` — the
    /// package stays AppKit-free on this seam).
    public static func production(
        daemonVersion: String?,
        opener: any FeedbackURLOpener
    ) -> FeedbackViewModel {
        let fileManager = FileManager.default
        let runner = BraidDoctorRunner.locate().map { BraidDoctorRunner(executable: $0) }
        let environment = FeedbackEnvironment(
            appVersion: Bundle.main.object(
                forInfoDictionaryKey: "CFBundleShortVersionString"
            ) as? String ?? "unknown",
            osVersion: ProcessInfo.processInfo.operatingSystemVersionString,
            daemonVersion: daemonVersion
        )
        var note: String?
        let store: any FeedbackDraftStoring
        if let directory = FeedbackDraftFileStore.defaultDirectory(fileManager: fileManager),
            let fileStore = FeedbackDraftFileStore(directory: directory, fileManager: fileManager)
        {
            store = fileStore
        } else {
            store = FeedbackMemoryStore()
            note =
                "Drafts could not be persisted — the private Application Support directory is unavailable."
        }
        return FeedbackViewModel(
            environment: environment,
            runner: runner,
            store: store,
            opener: opener,
            storageNote: note
        )
    }

    /// A test/preview convenience init note: pass the storage note the
    /// fallback store answered.
    public convenience init(
        environment: FeedbackEnvironment,
        runner: (any FeedbackDoctorRunning)?,
        store: any FeedbackDraftStoring,
        opener: any FeedbackURLOpener,
        now: @escaping @Sendable () -> Date = { Date() },
        limiter: FeedbackRateLimiter = FeedbackRateLimiter(),
        storageNote: String?
    ) {
        self.init(
            environment: environment, runner: runner, store: store,
            opener: opener, now: now, limiter: limiter
        )
        self.storageNote = storageNote
    }

    // MARK: Draft edits (A2: every change persists)

    public func select(kind: FeedbackKind) {
        draft.kind = kind
        persist()
    }

    public func edit(title: String) {
        draft.title = String(title.prefix(FeedbackDraft.maxTitleLength))
        persist()
    }

    public func edit(detail: String) {
        draft.detail = String(detail.prefix(FeedbackDraft.maxDetailLength))
        persist()
    }

    public func setDoctorSummaryIncluded(_ included: Bool) {
        draft.includeDoctorSummary = included
        if included, doctor == .idle {
            Task { await loadDoctor() }
        }
        persist()
    }

    /// Re-runs the doctor (the summary is a fresh machine answer, never a
    /// cached guess — INV-15).
    public func loadDoctor() async {
        guard let runner else {
            doctor = .cliMissing
            return
        }
        doctor = .loading
        do {
            let summary = try await runner.runDoctorJSON()
            doctor = .loaded(summary)
            draft.doctorSummary = summary
            persist()
        } catch {
            doctor = .unavailable(FeedbackViewModel.describe(error))
        }
    }

    /// Clears the draft (the kind stays — the pane's flow continues).
    public func resetDraft() {
        draft = FeedbackDraft(kind: draft.kind)
        doctor = .idle
        bundle = .idle
        submissionNote = nil
        rateNote = nil
        persist()
    }

    // MARK: Submit (T3 rate limit; the browser does the sending)

    /// The submit action: the rate limit first, then the prefilled issue
    /// opens in the user's browser. A block keeps the draft and says when
    /// to retry (A2); an allowed submit records the ledger and persists.
    public func submit() {
        rateNote = nil
        let timestamp = now()
        switch limiter.verdict(now: timestamp) {
        case let .blocked(retryAfterSeconds):
            rateNote =
                "You have already sent several reports today. Try again in \(Self.describeWait(retryAfterSeconds)) — the draft stays saved."
            persist()
        case .allowed:
            guard
                let url = FeedbackReportComposer.issueURL(
                    draft: draft, environment: environment
                )
            else {
                submissionNote =
                    "The issue link could not be built — use Copy report text and paste it into a new issue instead."
                return
            }
            limiter.record(now: timestamp)
            opener.open(url)
            submissionNote =
                "The prefilled issue opened in your browser. Review it there — nothing else was sent."
            persist()
        }
    }

    /// The exact text the preview shows and the copy action shares (A1:
    /// the preview is what will be shared — the same composer answers
    /// both, there is no second rendering).
    public var previewText: String {
        FeedbackReportComposer.preview(draft: draft, environment: environment)
    }

    /// The body text for the copy fallback (the email path — PRIVACY.md
    /// §4 publishes the issue tracker, no support address).
    public var reportBodyText: String {
        FeedbackReportComposer.body(draft: draft, environment: environment)
    }

    // MARK: Diagnostics bundle (T1: preview + explicit consent)

    /// Writes the bundle to the user-chosen destination (the pane shows
    /// the manifest preview first; this call IS the explicit consent).
    public func writeBundle(to destination: URL) async {
        bundle = .writing
        guard let runner else {
            bundle = .failed("The braid CLI was not found — run the bundle from a terminal instead.")
            return
        }
        do {
            try await runner.writeBundle(to: destination)
            bundle = .written(destination.path)
        } catch {
            bundle = .failed(FeedbackViewModel.describe(error))
        }
    }

    // MARK: Internals

    private func persist() {
        let state = FeedbackStoredState(
            draft: draft, ledger: limiter.submissions, savedAt: now()
        )
        do {
            try store.save(state)
            if saveFailed {
                saveFailed = false
                storageNote = nil
            }
        } catch {
            saveFailed = true
            storageNote = "The draft could not be saved: \(error.localizedDescription)"
        }
    }

    private static func describe(_ error: Error) -> String {
        switch error {
        case let doctorError as FeedbackDoctorError: doctorError.userMessage
        case let parseError as DoctorSummaryError: Self.describe(parseError)
        default: "The braid doctor could not run."
        }
    }

    private static func describe(_ error: DoctorSummaryError) -> String {
        switch error {
        case .empty: "The braid doctor answered nothing."
        case .tooLarge: "The braid doctor output was too large."
        case .notUTF8: "The braid doctor output was not readable text."
        case .notJSON: "The braid doctor output was not the documented JSON."
        case let .unknownStatus(status): "The braid doctor answered an unknown check status: \(status)."
        case .malformedEntry: "The braid doctor output did not match the documented shape."
        }
    }

    private static func describeWait(_ seconds: Int) -> String {
        switch seconds {
        case ..<120: "about a minute"
        case ..<3_600: "about \(seconds / 60) minutes"
        default: "about \(max(seconds / 3_600, 1)) hours"
        }
    }
}
