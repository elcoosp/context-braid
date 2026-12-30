// Domain payload mirrors (`BraidModels.swift`) — hand-maintained, M90 T1.
//
// Swift twin of the domain section of `packages/client/src/types.ts`: the
// payloads `crates/braid-model` puts on the wire that
// `schema/protocol.v2.json` references by `$ref` without defining (the
// schemars projection keeps them external). The protocol types these feed
// are generated into `Generated/ProtocolV2.swift` by
// `cargo run -p xtask -- codegen`, whose mirror contract
// (`EXPECTED_EXTERNAL_TYPES`) pins exactly which names this file must
// define: `ProjectWorkspace`, `SessionKind`, `SessionStatus` and
// `EditorCatalogEntry`. The remaining payloads below exist because
// `ProjectWorkspace`'s own fields reference them.
//
// Field rules follow the schema projection: a field outside the Rust
// struct's `required` set (serde default / skip_serializing_if) is Swift
// `Optional`; JSON keys stay lower_snake_case so synthesized Codable needs
// no CodingKeys. Unknown wire fields are tolerated (REQ-008).

import Foundation

/// The tab agent status (`braid_model::domain::AgentStatus`).
public enum AgentStatus: String, Codable, Sendable, CaseIterable {
    case idle
    case working
    case needsAttention = "needs_attention"
    case completed
}

/// The adapter health grammar (M37 T1): `ok | degraded | blind` — blind is
/// an honest state (INV-15), never presented as idle.
public enum AdapterHealthState: String, Codable, Sendable, CaseIterable {
    case ok
    case degraded
    case blind
}

/// The runtime-computed rollup of an adapter's canary assertions (M37 T1).
public struct AdapterHealth: Codable, Sendable, Equatable {
    /// The honest verdict.
    public var state: AdapterHealthState
    /// Canonical platform id (`zai`, `gemini`, …).
    public var adapter_id: String?
    /// Ids of the failed canary checks; the runtime caps the list (INV-13).
    public var failed_checks: [String]?

    public init(state: AdapterHealthState, adapter_id: String? = nil, failed_checks: [String]? = nil) {
        self.state = state
        self.adapter_id = adapter_id
        self.failed_checks = failed_checks
    }
}

/// The long-running task lifecycle phase of a browser coding agent (M43 T1).
public enum TaskPhase: String, Codable, Sendable, CaseIterable {
    case queued
    case running
    case waitingReview = "waiting_review"
    case prOpened = "pr_opened"
    case failed
}

/// The task hints the wave-3 adapters extract from a coding agent's page
/// (M43 T1/T2). `nil` on the payload for chat tabs and v0.2 clients.
public struct TaskHints: Codable, Sendable, Equatable {
    /// The task/session id the page carries.
    public var task_id: String
    /// The claimed lifecycle phase.
    public var phase: TaskPhase
    /// The extracted `owner/repo` reference (M43 A2), when known.
    public var repo_ref: String?
    /// The extracted branch hint, when known.
    public var branch: String?
    /// The extracted PR deep link (M43 A1), when known.
    public var pr_url: String?
    /// The extracted progress line (M43 T2), when known.
    public var progress: String?

    public init(
        task_id: String,
        phase: TaskPhase,
        repo_ref: String? = nil,
        branch: String? = nil,
        pr_url: String? = nil,
        progress: String? = nil
    ) {
        self.task_id = task_id
        self.phase = phase
        self.repo_ref = repo_ref
        self.branch = branch
        self.pr_url = pr_url
        self.progress = progress
    }
}

/// The window geometry of the tab's browser window
/// (`braid_model::domain::WindowBounds`).
public struct WindowBounds: Codable, Sendable, Equatable {
    public var left: Double
    public var top: Double
    public var width: Double
    public var height: Double

    public init(left: Double, top: Double, width: Double, height: Double) {
        self.left = left
        self.top = top
        self.width = width
        self.height = height
    }
}

/// The tab context the extension pushes (`braid_model::domain::TabContextPayload`).
public struct TabContextPayload: Codable, Sendable, Equatable {
    public var browser: String
    public var window_id: Int64
    public var tab_id: Int64
    public var opener_tab_id: Int64?
    public var incognito: Bool?
    public var url: String
    public var title: String
    public var context_snippet: String
    public var status: AgentStatus
    public var is_focused: Bool?
    public var window_bounds: WindowBounds?
    public var updated_at_ms: UInt64
    /// M37 T1: the adapter health verdict, `nil` when never computed.
    public var adapter_health: AdapterHealth?
    /// M43 T1: the long-running task hints, `nil` for chat tabs.
    public var task: TaskHints?
    /// M57 T1: the controlling tty of a terminal-backed session.
    public var tty: String?
    /// M58 T2: the git branch the session's editor workspace checked out.
    public var branch: String?
    /// M70 T1: the conversation identity the reporter computed (M39).
    public var conversation_id: String?
    /// M209 T2: the remote host an SSH-forwarded session connects to.
    public var remote_host: String?

    /// The required core; additive fields default to `nil`/`false` so
    /// previews and tests build payloads tersely (M90 T4).
    public init(
        browser: String,
        window_id: Int64,
        tab_id: Int64,
        url: String,
        title: String,
        context_snippet: String,
        status: AgentStatus,
        updated_at_ms: UInt64,
        opener_tab_id: Int64? = nil,
        incognito: Bool = false,
        is_focused: Bool = false,
        window_bounds: WindowBounds? = nil,
        adapter_health: AdapterHealth? = nil,
        task: TaskHints? = nil,
        tty: String? = nil,
        branch: String? = nil,
        conversation_id: String? = nil,
        remote_host: String? = nil
    ) {
        self.browser = browser
        self.window_id = window_id
        self.tab_id = tab_id
        self.url = url
        self.title = title
        self.context_snippet = context_snippet
        self.status = status
        self.updated_at_ms = updated_at_ms
        self.opener_tab_id = opener_tab_id
        self.incognito = incognito
        self.is_focused = is_focused
        self.window_bounds = window_bounds
        self.adapter_health = adapter_health
        self.task = task
        self.tty = tty
        self.branch = branch
        self.conversation_id = conversation_id
        self.remote_host = remote_host
    }
}

/// One merged pull request (`braid_model::domain::MergedPr`).
public struct MergedPr: Codable, Sendable, Equatable {
    public var number: UInt64
    public var title: String
    public var url: String
    /// M77 T2: the merge time as epoch ms (0 = the forge answered none).
    public var merged_at_ms: Int64?
    /// M77 T2: the PR author's login (empty when the forge omits it).
    public var author: String?
    /// M77 T2: the base branch the PR merged into.
    public var base_branch: String?
    /// M77 T3: newer than the repository's last visit.
    public var is_new: Bool?

    public init(number: UInt64, title: String, url: String) {
        self.number = number
        self.title = title
        self.url = url
    }
}

/// One failed check on the branch (M75 A2).
public struct BranchCiCheck: Codable, Sendable, Equatable {
    public var name: String
    public var url: String

    public init(name: String, url: String) {
        self.name = name
        self.url = url
    }
}

/// The M75 T2 branch-CI payload; `state` keeps the T2 vocabulary
/// (`pending | success | failure | neutral | unknown`).
public struct BranchCiPayload: Codable, Sendable, Equatable {
    public var branch: String
    public var state: String
    /// The remote head the forge reported; the exactly-once key rides it.
    public var head_sha: String?
    public var failing_checks: [BranchCiCheck]?

    public init(branch: String, state: String) {
        self.branch = branch
        self.state = state
    }
}

/// The M76 T1 PR payload for the checked-out branch (`state`: draft/open/
/// merged/closed; `review_decision`: approved/changes_requested/…).
public struct PrPayload: Codable, Sendable, Equatable {
    public var number: UInt64
    public var title: String
    public var url: String
    public var state: String
    public var review_decision: String
    public var merge_state: String?
    public var head_branch: String
    public var requested_reviewers: [String]?
    public var labels: [String]?
    /// Absent when the forge does not expose thread resolution (INV-15).
    public var unresolved_threads: UInt32?

    public init(number: UInt64, title: String, url: String, state: String, review_decision: String, head_branch: String) {
        self.number = number
        self.title = title
        self.url = url
        self.state = state
        self.review_decision = review_decision
        self.head_branch = head_branch
    }
}

/// The M79 A1 forge capability payload: the provider kind plus the verbs it
/// declares — the UI degrades gracefully when a verb is absent (INV-15).
public struct ForgeCapabilitiesPayload: Codable, Sendable, Equatable {
    /// The registry vocabulary (`github`, `gitlab`, `gitea`, …).
    public var provider: String
    /// The declared verbs in matrix order (`repo_info`, `branch_ci`, …).
    public var capabilities: [String]

    public init(provider: String, capabilities: [String]) {
        self.provider = provider
        self.capabilities = capabilities
    }
}

/// One forge-derived field's freshness (M88 T1): live / stale / unavailable
/// are first-class states instead of silent staleness.
public struct ForgeFreshnessPayload: Codable, Sendable, Equatable {
    /// `receipts` / `branch_ci` / `branch_pr` / `run_events`.
    public var field: String
    /// `live` / `stale` / `unavailable`.
    public var state: String
    /// `stale`: the age in seconds of the last-good data served.
    public var since_secs: UInt64?
    /// `unavailable`: the typed reason (`never_fetched`, `offline`, …).
    public var reason: String?
    /// `unavailable(rate_limited)`: the server's reset window in seconds.
    public var retry_after_secs: UInt64?

    public init(field: String, state: String) {
        self.field = field
        self.state = state
    }
}

/// One nested repository or submodule summarized under its parent (M87 T2);
/// `kind` carries the M87 vocabulary (`submodule` / `nested`).
public struct ChildRepoPayload: Codable, Sendable, Equatable {
    public var name: String
    public var path: String
    public var kind: String
    /// The child's checked-out branch; empty on a detached HEAD.
    public var branch: String?
    /// The child's own dirty file count.
    public var dirty: Int?
}

/// One issue/ticket reference resolved on a branch (M80 A1).
public struct IssueLinkPayload: Codable, Sendable, Equatable {
    /// The normalized key (`ABC-123`, `#123`).
    public var key: String
    /// The tracker family (`github` / `linear` / `jira` / `custom`).
    public var system: String
    /// The fetched title (empty when the connector is not configured).
    public var title: String?
    /// `open` / `closed`; empty when not fetched.
    public var state: String?
    /// The deep link the cockpit opens; empty when not fetched.
    public var url: String?

    public init(key: String, system: String) {
        self.key = key
        self.system = system
    }
}

/// One detected sub-project of a monorepo (M86 T2); `kind` carries the
/// manifest vocabulary (`pnpm` / `npm` / `yarn` / `cargo` / `go` / `python`).
public struct SubProjectPayload: Codable, Sendable, Equatable {
    public var name: String
    public var path: String
    public var kind: String
    /// The sub-project's own test command, when its manifest declares one.
    public var test_cmd: String?
}

/// One bound tab's match explanation (M69 T2/A2): confidence plus the
/// per-signal reasons ("Why is this here?").
public struct TabMatchDetail: Codable, Sendable, Equatable {
    public var browser: String
    public var window_id: Int64
    public var tab_id: Int64
    /// The matched repository (equals the workspace name).
    public var repo: String
    /// Decision confidence in `[0, 0.99]`.
    public var confidence: Double
    /// The human-readable reasons, strongest signal first.
    public var reasons: [String]

    public init(
        browser: String, window_id: Int64, tab_id: Int64, repo: String,
        confidence: Double, reasons: [String]
    ) {
        self.browser = browser
        self.window_id = window_id
        self.tab_id = tab_id
        self.repo = repo
        self.confidence = confidence
        self.reasons = reasons
    }
}

/// The per-workspace project reference (M71 T3): the unit-of-attention the
/// dashboards group and order by.
public struct ProjectRefPayload: Codable, Sendable, Equatable {
    public var name: String
    /// The display color hint (empty when unset).
    public var color: String?
    /// The display icon hint (empty when unset).
    public var icon: String?
    /// Whether the project is a favorite (the ordering pin, T2).
    public var favorite: Bool?

    public init(name: String) {
        self.name = name
    }
}

/// The workspace the dashboard renders (`braid_model::domain::ProjectWorkspace`).
public struct ProjectWorkspace: Codable, Sendable, Equatable {
    public var repo_name: String
    public var repo_path: String
    public var git_branch: String?
    public var dirty_files: Int?
    public var favorite_editor: String?
    public var last_commit_sha: String?
    public var last_commit_msg: String?
    public var last_commit_ts: Int64?
    public var commit_sparkline: [UInt32]?
    public var sparkline_png_path: String?
    /// M104 T2: the dark-appearance chart the M109 graphics service
    /// renders — additive like `sparkline_png_path`; nil/empty when the
    /// daemon predates the field (clients fall back to the light chart).
    public var sparkline_png_path_dark: String?
    public var repo_url: String?
    public var recent_prs: [MergedPr]?
    public var main_ci_status: String?
    public var tabs: [TabContextPayload]
    public var has_alert: Bool
    public var muted_until_ms: UInt64?
    /// M68 A1: the parent repository when this workspace is a worktree.
    public var worktree_of: String?
    /// M68 A1: the branch checked out in this worktree.
    public var worktree_branch: String?
    /// M75 T3: the structured CI status of the checked-out branch.
    public var branch_ci: BranchCiPayload?
    /// M76 T1: the open PR for the branch (honest absence, INV-15).
    public var pull_request: PrPayload?
    /// M77 A2: the receipts are last-good data served past their TTL.
    public var receipts_stale: Bool?
    /// M79 A1: the forge provider's declared capability vocabulary.
    public var forge_capabilities: ForgeCapabilitiesPayload?
    /// M87 T2: nested repositories summarized under this workspace.
    public var child_repos: [ChildRepoPayload]?
    /// M88 T1: the freshness of every forge-derived field.
    public var forge_freshness: [ForgeFreshnessPayload]?
    /// M69 A2: why each bound tab rides this workspace.
    public var match_details: [TabMatchDetail]?
    /// M71 T3: the project group this workspace belongs to.
    public var project: ProjectRefPayload?
    /// M80 A1: the issues/tickets the branch, PR title and HEAD reference.
    public var issue_links: [IssueLinkPayload]?
    /// M86 T2: the sub-projects detected inside this repository.
    public var sub_projects: [SubProjectPayload]?

    /// The required core; additive fields default to `nil` so previews and
    /// tests build payloads tersely (M90 T4).
    public init(
        repo_name: String,
        repo_path: String,
        tabs: [TabContextPayload],
        has_alert: Bool,
        git_branch: String? = nil,
        dirty_files: Int? = nil,
        favorite_editor: String? = nil,
        last_commit_sha: String? = nil,
        last_commit_msg: String? = nil,
        last_commit_ts: Int64? = nil,
        commit_sparkline: [UInt32]? = nil,
        sparkline_png_path: String? = nil,
        sparkline_png_path_dark: String? = nil,
        repo_url: String? = nil,
        recent_prs: [MergedPr]? = nil,
        main_ci_status: String? = nil,
        muted_until_ms: UInt64? = nil,
        worktree_of: String? = nil,
        worktree_branch: String? = nil,
        branch_ci: BranchCiPayload? = nil,
        pull_request: PrPayload? = nil,
        receipts_stale: Bool? = nil,
        forge_capabilities: ForgeCapabilitiesPayload? = nil,
        child_repos: [ChildRepoPayload]? = nil,
        forge_freshness: [ForgeFreshnessPayload]? = nil,
        match_details: [TabMatchDetail]? = nil,
        project: ProjectRefPayload? = nil,
        issue_links: [IssueLinkPayload]? = nil,
        sub_projects: [SubProjectPayload]? = nil
    ) {
        self.repo_name = repo_name
        self.repo_path = repo_path
        self.tabs = tabs
        self.has_alert = has_alert
        self.git_branch = git_branch
        self.dirty_files = dirty_files
        self.favorite_editor = favorite_editor
        self.last_commit_sha = last_commit_sha
        self.last_commit_msg = last_commit_msg
        self.last_commit_ts = last_commit_ts
        self.commit_sparkline = commit_sparkline
        self.sparkline_png_path = sparkline_png_path
        self.sparkline_png_path_dark = sparkline_png_path_dark
        self.repo_url = repo_url
        self.recent_prs = recent_prs
        self.main_ci_status = main_ci_status
        self.muted_until_ms = muted_until_ms
        self.worktree_of = worktree_of
        self.worktree_branch = worktree_branch
        self.branch_ci = branch_ci
        self.pull_request = pull_request
        self.receipts_stale = receipts_stale
        self.forge_capabilities = forge_capabilities
        self.child_repos = child_repos
        self.forge_freshness = forge_freshness
        self.match_details = match_details
        self.project = project
        self.issue_links = issue_links
        self.sub_projects = sub_projects
    }
}

/// The reporting kind of a session (M72 T1): `web | cli | editor`.
public enum SessionKind: String, Codable, Sendable, CaseIterable {
    /// A browser conversation (adapter or SPA identity derived).
    case web
    /// A CLI agent run (ASP report or process detection derived).
    case cli
    /// An editor-embedded agent (companion extension / editor registry).
    case editor
}

/// The honest lifecycle status of a session (M72 T1, INV-15):
/// `live | stale | unknown | blind | archived`.
public enum SessionStatus: String, Codable, Sendable, CaseIterable {
    /// Fresh activity inside the stale window.
    case live
    /// No activity inside the stale window — honest staleness.
    case stale
    /// No reporter signal at all (predates the status field).
    case unknown
    /// The adapter cannot read the page (M37 blind, INV-15).
    case blind
    /// The user archived the session (T4 `session.archive`); terminal.
    case archived
}

/// One settings-catalogue editor (M59 T2): a registry entry or a
/// user-defined `[editors.custom]` editor with the probe's installed flag.
/// Hand-mirrored because the type never joined the M6 schema projection.
public struct EditorCatalogEntry: Codable, Sendable, Equatable {
    /// Stable id (registry id or custom slug).
    public var id: String
    /// User-facing display name.
    public var label: String
    /// True when the installation probe finds the editor on this machine.
    public var installed: Bool
    /// True for the user-defined editors.
    public var custom: Bool

    public init(id: String, label: String, installed: Bool, custom: Bool) {
        self.id = id
        self.label = label
        self.installed = installed
        self.custom = custom
    }
}

/// One repository catalogue entry (`repo.list`, M66 T3): the generated
/// twin in `Generated/ProtocolV2.swift` is canonical (the M118 repair —
/// the hand mirror here predated the schema projection and redeclared
/// `RepoEntry`/`RepoListResult`, which refused to compile).

/// The alert categories the daemon can raise (`braid_platform::AlertKind`
/// snake_case on the wire). The notification delivery payload's `kind`.
/// Hand-mirrored: the alert taxonomy never joined the M6 schema closure
/// (the `EditorCatalogEntry` precedent).
public enum NotificationAlertKind: String, Codable, Sendable, CaseIterable {
    case needsAttention = "needs_attention"
    case zipReady = "zip_ready"
    case turnComplete = "turn_complete"
    case dropInboxZip = "drop_inbox_zip"
    case taskReview = "task_review"
    case taskFailed = "task_failed"
    case ciFailed = "ci_failed"
    case ciSucceeded = "ci_succeeded"
    case prUpdate = "pr_update"
}

/// M112 T3 (`docs/milestones/M112.md`): the interruption level by kind —
/// `braid_platform::InterruptionLevel` snake_case on the wire, mapped 1:1
/// onto `UNNotificationInterruptionLevel` by the app. An unknown wire
/// value decodes as `.active` (forward compatibility: the banner behaves
/// like a plain alert, never crashes the decode).
public enum NotificationInterruptionLevel: String, Codable, Sendable {
    case passive
    case active
    case timeSensitive = "time_sensitive"

    /// The level a payload carries when the field is absent (pre-M112
    /// daemons) or carries a value this client does not know.
    public static let fallback: NotificationInterruptionLevel = .active
}

/// M112 T2: what kind of image rides an optional notification attachment.
public enum NotificationAttachmentKind: String, Codable, Sendable {
    case sparkline
}

/// M112 T2: the optional notification attachment — the path of an
/// already-rendered content-addressed chart (`braid_platform::
/// NotificationAttachment`) the app hands to `UNNotificationAttachment`.
public struct NotificationAttachmentInfo: Codable, Sendable, Equatable {
    public var path: String
    public var kind: NotificationAttachmentKind

    public init(path: String, kind: NotificationAttachmentKind) {
        self.path = path
        self.kind = kind
    }
}

/// M112 T1: the finalized localized copy the daemon renders once
/// (`braid_platform::RenderedCopy`) — title/subtitle/body are decided
/// daemon-side ("many front-ends, one brain") so the app channel and the
/// one-shot argv transport serve byte-identical copy.
public struct NotificationRenderedCopy: Codable, Sendable, Equatable {
    public var title: String
    public var subtitle: String
    public var body: String

    public init(title: String, subtitle: String, body: String) {
        self.title = title
        self.subtitle = subtitle
        self.body = body
    }
}

/// One agent alert on the M111 app channel: the payload the
/// `notify.deliver` event carries (`braid_platform::NotificationPayload` —
/// the same JSON shape the one-shot helper's argv rides). Hand-mirrored
/// for the same reason as `EditorCatalogEntry`. A click routes through
/// `browser`/`window_id`/`tab_id` (`cb-focus`) or mutes the repo
/// (`cb-mute`) — the pre-M111 helper delegate's contract, preserved.
///
/// The M112 additive fields (`session_id`, `summary`, `relevance`,
/// `interruption`, `attachment`, `rendered`) decode as `nil`/`.active`
/// when a pre-M112 daemon omits them (custom `init(from:)`), and older
/// clients ignore them via the JSON decoder's default behaviour — the
/// wire stays backward-compatible in both directions.
public struct NotificationDelivery: Codable, Sendable, Equatable {
    public var repo_name: String
    public var browser: String
    public var window_id: Int64
    public var tab_id: Int64
    public var url: String
    public var kind: NotificationAlertKind
    public var raw_title: String
    /// M112 T1/A2: the stable session id — notifications for the same
    /// session stack in one thread (`threadIdentifier`).
    public var session_id: String?
    /// M112 T1: the adapter-provided turn summary (present only when the
    /// user opted in daemon-side).
    public var summary: String?
    /// M112 T1: the relevance score (0–100) the delivery tail computed.
    public var relevance: UInt8?
    /// M112 T3: the interruption level by kind (`.active` when absent).
    public var interruption: NotificationInterruptionLevel
    /// M112 T2: the optional chart attachment.
    public var attachment: NotificationAttachmentInfo?
    /// M112 T1: the finalized localized copy the daemon stamped.
    public var rendered: NotificationRenderedCopy?
    /// M113 T1: the per-kind action set the daemon stamped (semantic action
    /// + rendered label). Empty for payloads that predate the field.
    public var actions: [NotificationActionView]?
    /// M114 T1/A2 (`docs/milestones/M114.md`): the daemon-resolved sound
    /// (`.system` when absent — the pre-M114 default sound).
    public var sound: NotificationSound
    /// M115 T1 (`docs/milestones/M115.md`): the stable
    /// `(session, turn, kind)` identifier — the update-in-place identity
    /// the notification request carries and the withdrawal stream names.
    public var identifier: String?
    /// M115 T2: the localized kind label the grouped stack renders as the
    /// summary argument (absent for pre-M115 daemons).
    public var summary_argument: String?

    public init(
        repo_name: String, browser: String, window_id: Int64, tab_id: Int64,
        url: String, kind: NotificationAlertKind, raw_title: String,
        session_id: String? = nil, summary: String? = nil,
        relevance: UInt8? = nil,
        interruption: NotificationInterruptionLevel = .active,
        attachment: NotificationAttachmentInfo? = nil,
        rendered: NotificationRenderedCopy? = nil,
        actions: [NotificationActionView]? = nil,
        sound: NotificationSound = .system,
        identifier: String? = nil,
        summary_argument: String? = nil
    ) {
        self.repo_name = repo_name
        self.browser = browser
        self.window_id = window_id
        self.tab_id = tab_id
        self.url = url
        self.kind = kind
        self.raw_title = raw_title
        self.session_id = session_id
        self.summary = summary
        self.relevance = relevance
        self.interruption = interruption
        self.attachment = attachment
        self.rendered = rendered
        self.actions = actions
        self.sound = sound
        self.identifier = identifier
        self.summary_argument = summary_argument
    }

    private enum CodingKeys: String, CodingKey {
        case repo_name, browser, window_id, tab_id, url, kind, raw_title
        case session_id, summary, relevance, interruption, attachment, rendered
        case actions, sound, identifier, summary_argument
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        repo_name = try container.decode(String.self, forKey: .repo_name)
        browser = try container.decode(String.self, forKey: .browser)
        window_id = try container.decode(Int64.self, forKey: .window_id)
        tab_id = try container.decode(Int64.self, forKey: .tab_id)
        url = try container.decode(String.self, forKey: .url)
        kind = try container.decode(NotificationAlertKind.self, forKey: .kind)
        raw_title = try container.decode(String.self, forKey: .raw_title)
        session_id = try container.decodeIfPresent(String.self, forKey: .session_id)
        summary = try container.decodeIfPresent(String.self, forKey: .summary)
        relevance = try container.decodeIfPresent(UInt8.self, forKey: .relevance)
        // Unknown future levels degrade to the banner default, never a
        // failed decode (the delivery stream must survive the wire, INV-15).
        interruption = (try? container.decode(
            NotificationInterruptionLevel.self, forKey: .interruption
        )) ?? .fallback
        attachment = try container.decodeIfPresent(
            NotificationAttachmentInfo.self, forKey: .attachment
        )
        rendered = try container.decodeIfPresent(
            NotificationRenderedCopy.self, forKey: .rendered
        )
        // M113 T1: the stamped action set (empty for pre-M113 payloads).
        actions = try container.decodeIfPresent([NotificationActionView].self, forKey: .actions)
        // M114 T1: the daemon-resolved sound; unknown future forms degrade
        // to the system default, never a failed decode (INV-15).
        sound = (try? container.decode(NotificationSound.self, forKey: .sound)) ?? .system
        // M115: the stable identifier and summary argument (pre-M115
        // payloads omit both — the update-in-place identity is absent).
        identifier = try container.decodeIfPresent(String.self, forKey: .identifier)
        summary_argument = try container.decodeIfPresent(String.self, forKey: .summary_argument)
    }
}

/// M113 T1: one stamped notification action — the semantic action with the
/// daemon-rendered localized label. Wire: flattened tagged enum
/// (`{"action":"snooze","preset":"one_hour","label":"…"}`).
public struct NotificationActionView: Codable, Sendable, Equatable {
    public var action: NotificationAction
    public var label: String

    public init(action: NotificationAction, label: String) {
        self.action = action
        self.label = label
    }
}

/// M114 T1 (`docs/milestones/M114.md`): the daemon-resolved notification
/// sound — the wire form of `braid_model::config_notify::NotificationSound`
/// (`"system"`, `"silent"` or `{"named": "Submarine.aiff"}`). Unknown
/// future forms degrade to `.system` at the decode site (INV-15).
public enum NotificationSound: Codable, Sendable, Equatable {
    case system
    case silent
    case named(String)

    public init(from decoder: Decoder) throws {
        if let string = try? decoder.singleValueContainer().decode(String.self) {
            switch string {
            case "system": self = .system
            case "silent": self = .silent
            default: self = .named(string)
            }
        } else {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            self = .named(try container.decode(String.self, forKey: .named))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .system: try container.encode("system")
        case .silent: try container.encode("silent")
        case .named(let name): try container.encode(["named": name])
        }
    }

    private enum CodingKeys: String, CodingKey {
        case named
    }
}

/// M114 T2: the `sound.preview` result hand mirror (`docs/milestones/M114.md`
/// — the settings window's sound pane; the M118 repair adds the twin the
/// client verb decodes, the wire form of `braid_proto::v2::SoundPreviewResult`).
public struct SoundPreviewResult: Codable, Sendable, Equatable {
    /// The echoed alert kind.
    public var kind: String
    /// The resolved sound the daemon just previewed.
    public var sound: NotificationSound

    public init(kind: String, sound: NotificationSound) {
        self.kind = kind
        self.sound = sound
    }
}

/// M119 T1 (`docs/milestones/M119.md`): the `repo.add` result hand mirror
/// (the onboarding's repo-roots step; the wire form of
/// `braid_proto::v2::RepoAddResult` — M66 T3's pin answer).
public struct RepoAddResult: Codable, Sendable, Equatable {
    /// The discovered display name the daemon pinned.
    public var repo_name: String
    /// The canonical path the daemon pinned.
    public var path: String
    /// Whether the pin landed (an already-pinned root answers `true`).
    public var pinned: Bool

    public init(repo_name: String, path: String, pinned: Bool) {
        self.repo_name = repo_name
        self.path = path
        self.pinned = pinned
    }
}

/// M113: the semantic notification action vocabulary (Focus, Mute, Snooze,
/// Open diff, Open PR, Open run, Apply artifact) the app's router keys on.
public enum NotificationAction: Codable, Sendable, Equatable {
    case focus
    case mute(duration_ms: UInt64)
    case snooze(preset: String)
    case openDiff
    case openPr(url: String)
    case openRun(url: String)
    case applyArtifact(artifact_id: String)

    private enum Kind: String, Codable {
        case focus, mute, snooze, open_diff, open_pr, open_run, apply_artifact
    }

    private enum CodingKeys: String, CodingKey {
        case action, duration_ms, preset, url, artifact_id
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(Kind.self, forKey: .action) {
        case .focus: self = .focus
        case .mute: self = .mute(duration_ms: try c.decode(UInt64.self, forKey: .duration_ms))
        case .snooze: self = .snooze(preset: try c.decode(String.self, forKey: .preset))
        case .open_diff: self = .openDiff
        case .open_pr: self = .openPr(url: try c.decode(String.self, forKey: .url))
        case .open_run: self = .openRun(url: try c.decode(String.self, forKey: .url))
        case .apply_artifact: self = .applyArtifact(artifact_id: try c.decode(String.self, forKey: .artifact_id))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .focus: try c.encode(Kind.focus, forKey: .action)
        case .mute(let ms):
            try c.encode(Kind.mute, forKey: .action)
            try c.encode(ms, forKey: .duration_ms)
        case .snooze(let preset):
            try c.encode(Kind.snooze, forKey: .action)
            try c.encode(preset, forKey: .preset)
        case .openDiff: try c.encode(Kind.open_diff, forKey: .action)
        case .openPr(let url):
            try c.encode(Kind.open_pr, forKey: .action)
            try c.encode(url, forKey: .url)
        case .openRun(let url):
            try c.encode(Kind.open_run, forKey: .action)
            try c.encode(url, forKey: .url)
        case .applyArtifact(let id):
            try c.encode(Kind.apply_artifact, forKey: .action)
            try c.encode(id, forKey: .artifact_id)
        }
    }

    /// The macOS `UNNotificationAction` identifier (stable wire contract).
    public var identifier: String {
        switch self {
        case .focus: return "cb-focus"
        case .mute: return "cb-mute"
        case .snooze(let preset):
            switch preset {
            case "ten_minutes": return "cb-snooze-10m"
            case "one_hour": return "cb-snooze-1h"
            default: return "cb-snooze-tomorrow"
            }
        case .openDiff: return "cb-open-diff"
        case .openPr: return "cb-open-pr"
        case .openRun: return "cb-open-run"
        case .applyArtifact: return "cb-apply-artifact"
        }
    }
}


/// M115 T1 (`docs/milestones/M115.md`): the `notify.withdraw` event payload
/// — the delivered notification identifiers the app must
/// `removeDeliveredNotifications` with, and the trigger that asked for it
/// (`focus` / `resume` / `mute` / `session_end` / `expired`). The reason is
/// a stable token, decoded as a plain string so an unknown future trigger
/// still surfaces honestly.
public struct NotificationWithdrawal: Codable, Sendable, Equatable {
    public var identifiers: [String]
    public var reason: String

    public init(identifiers: [String], reason: String) {
        self.identifiers = identifiers
        self.reason = reason
    }
}

/// M117 T1 (`docs/milestones/M117.md`): the attention-inbox badge counts —
/// the per-state counts the `inbox.changed` push and the `inbox.list`
/// snapshot carry. The menu bar and the Dock badge render the *new + seen*
/// pending total (snoozed items are parked, not pending attention).
///
/// Hand-mirrored like the delivery/withdrawal payloads: the `inbox.*`
/// catalogue rides the same wire but the `AttentionItem` domain graph
/// stays a hand mirror (the M116 gap note names the fast-follow this
/// train closes). Unknown fields decode-ignored; missing counts decode as
/// 0 (a pre-M116 daemon never sends the push at all).
public struct InboxCounts: Codable, Sendable, Equatable {
    public var new: UInt64
    public var seen: UInt64
    public var snoozed: UInt64

    public init(new: UInt64 = 0, seen: UInt64 = 0, snoozed: UInt64 = 0) {
        self.new = new
        self.seen = seen
        self.snoozed = snoozed
    }

    /// The pending total the attention surfaces render — everything the
    /// user has not handled yet (raised or presented), parked items
    /// excluded (they return on time and surface then).
    public var pending: UInt64 { new &+ seen }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.new = try container.decodeIfPresent(UInt64.self, forKey: .new) ?? 0
        self.seen = try container.decodeIfPresent(UInt64.self, forKey: .seen) ?? 0
        self.snoozed = try container.decodeIfPresent(UInt64.self, forKey: .snoozed) ?? 0
    }

    private enum CodingKeys: String, CodingKey {
        case new, seen, snoozed
    }
}

/// M116 T1: the `inbox.changed` push payload — the queue's badge counts
/// after every raise, ack, snooze, auto-resolve and snooze-return (INV-04:
/// the push is the delta signal, the list read is the snapshot).
public struct InboxChangedEvent: Codable, Sendable, Equatable {
    public var counts: InboxCounts

    public init(counts: InboxCounts) {
        self.counts = counts
    }
}

/// M116 T1: one attention item of the `inbox.list` snapshot, decoded to
/// the fields the attention surfaces read — the stable id, the session it
/// belongs to, the reason, the repo label, the tab identity for the jump
/// and the lifecycle state. The full domain graph stays daemon-side; the
/// item is a read view (INV-15), never an editor.
public struct InboxItem: Codable, Sendable, Equatable {
    /// The item lifecycle state (`new` / `seen` / `snoozed` / `resolved`)
    /// — a stable token, decoded as a plain string so an unknown future
    /// state still surfaces honestly.
    public var state: String
    /// The reason kind (`needs_attention`, `zip_ready`, …).
    public var reason: String
    /// The repo label the alert carried.
    public var repo: String
    /// The stable id (the delivered alert's dedup id) the triage actions
    /// address.
    public var id: String
    /// The session identity, when the reporter published one.
    public var session: String?
    /// The tab id the jump targets.
    public var tab_id: Int64
    /// The epoch-ms raise time.
    public var since_ms: UInt64

    public init(
        state: String, reason: String, repo: String, id: String, session: String?,
        tab_id: Int64, since_ms: UInt64
    ) {
        self.state = state
        self.reason = reason
        self.repo = repo
        self.id = id
        self.session = session
        self.tab_id = tab_id
        self.since_ms = since_ms
    }
}

/// M116 T2: the `inbox.list` result — the active items in the shared
/// inbox order plus the badge counts (the push is the delta, this is the
/// snapshot the surfaces start from).
public struct InboxListResult: Codable, Sendable, Equatable {
    public var items: [InboxItem]
    public var counts: InboxCounts

    public init(items: [InboxItem], counts: InboxCounts) {
        self.items = items
        self.counts = counts
    }
}

/// M118 T1: the `inbox.ack` result hand mirror (`docs/milestones/M118.md`:
/// the widget ack button's verb — the client twin of
/// `braid_proto::v2::InboxAckResult`). `false` answers an unknown or
/// already-resolved id honestly (INV-15) — the surface reports it, it
/// never fabricates a success.
public struct InboxAckResult: Codable, Sendable, Equatable {
    /// Whether the item was resolved by this ack.
    public var resolved: Bool

    public init(resolved: Bool) {
        self.resolved = resolved
    }
}


// M152 (`docs/milestones/M152.md`): the session-notes domain payloads —
// the hand mirror of `braid_model::notes` (the EXPECTED_EXTERNAL_TYPES
// contract; the store and the note.* wire verbs carry these documents).

/// What a derived note link points at (T2).
public enum NoteLinkKind: String, Codable, Sendable {
    case commit
    case pullRequest = "pull_request"
}

/// One derived link (T2): metadata ids only — never resolved.
public struct NoteLink: Codable, Hashable, Sendable {
    public let kind: NoteLinkKind
    public let sha: String?
    public let repo: String?
    public let number: Int64?
}

/// What a bookmark addresses (T1). Metadata only — never fetched.
public enum BookmarkKind: String, Codable, Sendable {
    case conversationUrl = "conversation_url"
    case turnMarker = "turn_marker"
}

/// One session note (T1): the user's Markdown annotation.
public struct SessionNote: Codable, Hashable, Sendable {
    public let id: String
    public let session_id: String?
    public let repo: String?
    public let body: String
    public let links: [NoteLink]
    public let created_ms: Int64
    public let updated_ms: Int64
}

/// One session bookmark (T1): a metadata-only address.
public struct SessionBookmark: Codable, Hashable, Sendable {
    public let id: String
    public let session_id: String
    public let kind: BookmarkKind
    public let target: String
    public let label: String?
    public let created_ms: Int64
    public let updated_ms: Int64
}
