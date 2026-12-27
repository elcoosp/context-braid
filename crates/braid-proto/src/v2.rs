//! Protocol v2 envelope and payload types (`docs/protocol/v2.md`).
//!
//! Schema-first by M6 (`docs/milestones/M6.md` T1): every type carries
//! `schemars::JsonSchema` so `xtask codegen` emits `schema/protocol.v2.json`
//! and the generated `@context-braid/client` validators can drift-check the
//! wire contract. The M7 server implements the dispatch over these shapes.

use braid_model::domain::{ProjectWorkspace, TabContextPayload};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Wire envelope for every v2 message (`docs/protocol/v2.md` §3).
///
/// `params`/`result` are typed per method by the dedicated param/result
/// structs below; the envelope carries them as serde values so unknown
/// future methods need no envelope change (REQ-008).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Envelope {
    /// Protocol major version (REQ-001); responses echo the request's value.
    pub v: u16,
    /// Correlation id (REQ-002): responses reuse the request id, events get
    /// unique ids.
    pub id: String,
    /// Message kind (REQ-003).
    pub kind: EnvelopeKind,
    /// Method name for `kind: "request"` (REQ-004).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// Event name for `kind: "event"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    /// Request parameters (REQ-005).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Value>,
    /// Response result (REQ-006).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    /// Error object for failed responses (REQ-007).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ProtocolError>,
    /// Event payload (`docs/protocol/v2.md` §6/§7); responses use `result`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    /// Event timestamp, epoch ms (REQ-009).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts: Option<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EnvelopeKind {
    Request,
    Response,
    Event,
    Error,
}

/// Error object per the M5 registry (`docs/protocol/v2.md` §9).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProtocolError {
    /// Registry code (`E1xxx` transport, `E2xxx` auth, `E3xxx` validation,
    /// `E4xxx` state, `E5xxx` platform) as its integer value (e.g. 1002).
    pub code: u16,
    /// Stable English technical message (REQ-047).
    pub message: String,
    /// Optional structured context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    /// Registry title (M29 T1/A1): the canonical, actionable name of the
    /// failure, straight from `schema/error_codes.yaml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Registry remedy (M29 A1): what the user should do next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
    /// Documentation link for the code (M29 T1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
}

/// Client roles (REQ-012).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClientRole {
    Extension,
    Raycast,
    Cli,
    App,
    Plugin,
}

/// `session.open` params (REQ-012/REQ-014). M23 T1
/// (`docs/milestones/M23.md`): the handshake carries the client's component
/// identity — which shipping component it is, its own release version
/// (`client_version`) and the protocol majors it can speak — so the daemon
/// computes the compatibility verdict and answers
/// `ok | upgrade_client | upgrade_daemon | degraded(features)`. Every M23
/// field is optional: pre-M23 clients keep the exact M7 wire shape.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionOpenParams {
    pub role: ClientRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
    /// Protocol majors the client accepts, e.g. `["v2", "v1-shim"]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accept: Vec<String>,
    /// M23 T1: the shipping component declaring itself (`raycast`,
    /// `extension`, `host`, `cli`, `app`, `plugin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    /// M23 T1: lowest protocol major the client speaks (e.g. `"v1"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_min: Option<String>,
    /// M23 T1: highest protocol major the client speaks (e.g. `"v2"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_max: Option<String>,
}

/// `session.open` result: the negotiated capabilities (REQ-013). The M7
/// handshake additionally reports the daemon version and server time
/// (`docs/milestones/M7.md` T3). M23 T1: the computed compatibility verdict
/// rides alongside — `None` for clients that declared no identity (the
/// pre-M23 wire shape), `Some` verdict for every client that does.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionCapabilities {
    pub protocol: String,
    pub heartbeat_ms: u64,
    pub max_frame: u32,
    pub events: Vec<String>,
    pub features: Vec<String>,
    /// Daemon crate version serving the session (M7 T3).
    pub daemon_version: String,
    /// Server wall-clock epoch ms at handshake time (M7 T3).
    pub server_time_ms: u64,
    /// M23 T1: the compatibility verdict the daemon computed from the
    /// client's declared identity against `schema/compat.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<crate::v2_compat::CompatibilityVerdict>,
}

/// `session.ping` result (heartbeat answer, REQ-015).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SessionPingResult {
    pub server_time_ms: u64,
}

/// `tab.sync` params (idempotent snapshot upload, REQ-023).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TabSyncParams {
    pub browser: String,
    /// M46 T1: the browser profile the tabs belong to.
    #[serde(default = "crate::default_profile_id")]
    pub profile_id: String,
    pub tabs: Vec<TabContextPayload>,
}

/// `tab.sync` result.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TabSyncResult {
    pub accepted: u32,
    pub deduplicated: u32,
}

/// `tab.focus` / `tab.notify_focused` params.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TabFocusParams {
    pub browser: String,
    /// M46 T1: the profile the focus applies to.
    #[serde(default = "crate::default_profile_id")]
    pub profile_id: String,
    pub window_id: i64,
    pub tab_id: i64,
}

/// `dashboard.get` / `dashboard.updated` payload.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DashboardPayload {
    pub projects: Vec<ProjectWorkspace>,
    /// M72 A3 (`docs/milestones/M72.md`): the uniform session summaries —
    /// web, CLI and editor sessions render in one shape. Additive
    /// (serde default): v0.2 clients ignore the field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<SessionSummary>,
}

/// `dashboard.subscribe` params (REQ-037).
#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
pub struct DashboardSubscribeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_snapshot: Option<bool>,
}

/// `dashboard.subscribe` result (REQ-037).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DashboardSubscribeResult {
    pub subscription_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<DashboardPayload>,
}

/// `dashboard.unsubscribe` params (REQ-030: idempotent).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DashboardUnsubscribeParams {
    pub subscription_id: String,
}

/// `notify.subscribe` params (M111 T1): deliberately empty — the delivery
/// subscription binds to the connection (REQ-036) and the event kind is
/// fixed; re-subscribing is idempotent.
#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
pub struct NotifySubscribeParams {}

/// `notify.subscribe` result (M111 T1): the subscribed state and the event
/// kind this connection receives from the delivery tail.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct NotifySubscribeResult {
    pub subscribed: bool,
    /// The server event the connection now receives (a stable string the
    /// client's routing table names explicitly).
    pub event: String,
    /// M115 T1 (`docs/milestones/M115.md`): the withdrawal event the same
    /// connection receives when the lifecycle manager removes delivered
    /// banners (focus, resume, mute, session end, expiry). Omitted by
    /// daemons predating M115 — an older client never opens the withdrawal
    /// stream (honest additive read).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub withdraw_event: String,
    /// M116 T1 (`docs/milestones/M116.md`): the attention-inbox change
    /// event the same connection receives on every raise, ack, snooze,
    /// auto-resolve and snooze-return. Omitted by daemons predating M116 —
    /// an older client never opens the inbox stream (honest additive read).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub inbox_event: String,
}

/// The `notify.withdraw` event payload (M115 T1): the delivered
/// notification identifiers the app must `removeDeliveredNotifications`
/// with, and the trigger that asked for it. The identifiers are the
/// daemon-stamped `(session, turn, kind)` values the delivery carried.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct NotifyWithdrawalEvent {
    /// The stable identifiers to remove.
    pub identifiers: Vec<String>,
    /// The trigger token (`focus` / `resume` / `mute` / `session_end` /
    /// `expired`) — stable, comparable, user-content-free.
    pub reason: String,
}

/// The per-state badge counts (M116 T2): the queue split the UIs render —
/// the menu-bar badge reads `new`, the inbox header renders the full split.
/// Carried by both `InboxListResult` and the `inbox.changed` push.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, JsonSchema)]
pub struct InboxCounts {
    /// Items in the `new` state (raised, not yet presented).
    pub new: u64,
    /// Items in the `seen` state (presented, unhandled).
    pub seen: u64,
    /// Items parked in the `snoozed` state.
    pub snoozed: u64,
}

/// The `inbox.changed` event payload (M116 T1: "persisted and driven by
/// events"): the queue's badge counts after every raise, ack, snooze,
/// auto-resolve and snooze-return — the app and Raycast refresh their
/// inbox view and badge from these counts (INV-04: the push is the delta
/// signal, the list read is the snapshot).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct InboxChangedEvent {
    /// The per-state counts after the change.
    pub counts: InboxCounts,
}

/// `inbox.list` params (M116 T2): the honest snapshot of the attention
/// queue — active items in the shared inbox order plus the badge counts.
/// Params are empty today; the shape exists so the wire contract is
/// explicit (REQ-008: unknown future filters need no envelope change).
#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
pub struct InboxListParams {}

/// `inbox.list` result (M116 T2): the active queue in the shared inbox
/// order (the A2 ordering — the same function the jump consults) plus the
/// per-state badge counts.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct InboxListResult {
    /// The active (`new`/`seen`/`snoozed`) items in inbox order.
    pub items: Vec<braid_model::attention::AttentionItem>,
    /// The per-state badge counts.
    pub counts: InboxCounts,
}

/// `inbox.ack` params (M116 T2): acknowledge one item by its stable id —
/// the E action. Acknowledged items resolve (A1: handled items disappear
/// and stay gone).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct InboxAckParams {
    /// The stable id (the delivered alert's dedup id).
    pub id: String,
}

/// `inbox.ack` result (M116 T2): whether a live item matched and resolved;
/// `false` answers an unknown or already-resolved id honestly (INV-15).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
pub struct InboxAckResult {
    /// Whether the item was resolved by this ack.
    pub resolved: bool,
}

/// `inbox.snooze` params (M116 T2): park one item until one of the M113
/// presets' bounds — the S action. The preset type is validated on the
/// wire like `repo.snooze` (an unknown preset is the E3004 rejection).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct InboxSnoozeParams {
    /// The stable id (the delivered alert's dedup id).
    pub id: String,
    /// The snooze preset (the M113 vocabulary).
    pub preset: braid_model::snooze::SnoozePreset,
}

/// `inbox.snooze` result (M116 T2): the epoch-ms bound the item returns at
/// (A1: "snoozed items return on time").
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
pub struct InboxSnoozeResult {
    /// When the parked item returns to `new` (epoch ms).
    pub snoozed_until_ms: u64,
}

/// Patch operation of a `dashboard.updated` delta (M8 T1: custom keyed
/// patches per project, carried on the containing project payload). `upsert`
/// carries the full workspace on the patch; `remove` names a project that
/// left the dashboard. Variant docs are omitted so schemars projects a flat
/// `enum` (the M6 drift test's enum branch).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DashboardPatchOp {
    Upsert,
    Remove,
}

/// One keyed patch: identified by `repo_name`, carrying the project state for
/// upserts (M8 T1).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DashboardPatch {
    pub op: DashboardPatchOp,
    pub repo_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectWorkspace>,
}

/// `dashboard.updated` event payload (M8 T1): a monotonically increasing
/// per-subscription `seq`, optional keyed patches, or a full snapshot after a
/// lag (REQ-032: `recovery` resync hint — A2 "never a corrupted state").
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DashboardUpdatedEvent {
    pub seq: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recovery: bool,
    /// Full snapshot; present instead of `patches` on resync/oversized diffs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full: Option<DashboardPayload>,
    /// Keyed per-project patches; empty when `full` is present.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<DashboardPatch>,
}

/// `repo.open` params (REQ-048: path must be a discovered repo).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoOpenParams {
    pub repo_path: String,
    pub target: RepoOpenTarget,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RepoOpenTarget {
    Editor,
    Terminal,
}

/// `terminal.focus` params (M57 T1/T2, `docs/milestones/M57.md`): raise the
/// tab/pane hosting a detected session, addressed by its controlling tty,
/// its process id or — for SSH-forwarded sessions (M209 T2) — by the remote
/// host the local `ssh <host>` tab is connected to. Exactly one of
/// `tty`/`pid`/`remote_host` must be present — the daemon resolves the
/// configured terminal through the registry
/// (`E3003` when the configured id is unknown) and degrades to app
/// activation when the driver cannot reach the session (`E5001` only when
/// even the fallback fails, M57 A2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
pub struct TerminalFocusParams {
    /// The session's controlling tty (`/dev/ttys001`, `/dev/pts/3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tty: Option<String>,
    /// The session's process id (M53 sweep evidence).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// The remote host the session's local SSH connection targets (M209 T2,
    /// `docs/milestones/M209.md`): the daemon classifies its M53 sweep into
    /// `ssh <host>` sessions and raises the tab hosting the connection. An
    /// SSH-forwarded reporter has no local tty or pid to address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_host: Option<String>,
}

/// `repo.mute` params (M0 mute semantics).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoMuteParams {
    pub repo_name: String,
    pub duration_ms: u64,
}

/// `repo.mute` result.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoMuteResult {
    pub muted_until_ms: u64,
}

/// `repo.snooze` params (M113 T2, `docs/milestones/M113.md`): arms a
/// bounded silence window from one of the plan's presets — the same
/// vocabulary the notification action buttons stamp, so the button and
/// the handler speak one language. Unlike `repo.mute`'s toggle, snooze
/// arm-or-extends (INV-14: clicking a snooze button can never un-silence).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SnoozeParams {
    pub repo_name: String,
    /// The snooze preset; `tomorrow` resolves to the next calendar day's
    /// 09:00 in the daemon's local timezone.
    pub preset: braid_model::snooze::SnoozePreset,
}

/// `repo.snooze` result: the effective bound the window now carries.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SnoozeResult {
    pub snoozed_until_ms: u64,
}

/// `repo.set_root` params (M0 H-054).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoSetRootParams {
    pub root_dir: String,
}

/// `repo.add` params (M66 T3, `docs/milestones/M66.md`): pin a repository
/// into the catalogue so it is listed even outside any configured root.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoAddParams {
    pub path: String,
}

/// `repo.add` result: the discovered display name and the pin outcome.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoAddResult {
    pub repo_name: String,
    pub path: String,
    pub pinned: bool,
}

/// `repo.remove` params (M66 T3): unpin a repository from the catalogue.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoRemoveParams {
    pub path: String,
}

/// `repo.remove` result: whether a pin was actually removed.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoRemoveResult {
    pub removed: bool,
}

/// One repository catalogue entry (`repo.list`, M66 T3).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RepoEntry {
    pub name: String,
    pub path: String,
    pub pinned: bool,
}

/// `repo.list` result: the discovered catalogue, sorted by name.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct RepoListResult {
    pub repos: Vec<RepoEntry>,
}

/// `worktree.list` params (M68 T1, `docs/milestones/M68.md`): the
/// repository whose main + linked worktrees are listed.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeListParams {
    pub repo_path: String,
}

/// One worktree entry (M68 T1): the main working tree or a linked worktree
/// with its branch and HEAD.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeEntry {
    /// Directory name of the worktree.
    pub name: String,
    /// Absolute path of the working tree.
    pub path: String,
    /// Short branch name; empty when `detached`.
    pub branch: String,
    /// Abbreviated (7-char) HEAD commit.
    pub head_sha: String,
    /// True for the repository's main working tree.
    pub is_main: bool,
    /// True when the working tree vanished while the metadata lingers
    /// (honest state, INV-15; `worktree.prune` cleans these).
    pub prunable: bool,
    /// True when the worktree is on a detached HEAD.
    pub detached: bool,
}

/// `worktree.list` result: the main working tree first, linked worktrees
/// sorted by path (M68 T1).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeListResult {
    pub worktrees: Vec<WorktreeEntry>,
}

/// `worktree.create` params (M68 T1): create a worktree on `branch`
/// (created from HEAD when missing) named `<repo>-<branch>` in
/// `parent_dir`, or beside the repository when omitted.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeCreateParams {
    pub repo_path: String,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_dir: Option<String>,
}

/// `worktree.create` result: the created entry.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeCreateResult {
    pub worktree: WorktreeEntry,
}

/// `worktree.remove` params (M68 T4): the confirmation flag is required
/// for dirty worktrees ("refuse deleting dirty worktrees; show
/// confirmations") — the refusal is the coded `E4002` state conflict.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeRemoveParams {
    pub worktree_path: String,
    #[serde(default)]
    pub confirm_dirty: bool,
}

/// `worktree.remove` result.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeRemoveResult {
    pub removed: bool,
}

/// `worktree.prune` params (M68 T1/A2): clean metadata whose working tree
/// vanished.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreePruneParams {
    pub repo_path: String,
}

/// `worktree.prune` result: how many stale entries were cleaned.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreePruneResult {
    pub pruned: u32,
}

/// `worktree.open` params (M68 T1): open a worktree like any repository
/// target — reuses the `repo.open` target grammar (REQ-048).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorktreeOpenParams {
    pub worktree_path: String,
    pub target: RepoOpenTarget,
}

/// `config.set` params (REQ-049: unknown editor ids are `E3003`).
#[derive(Debug, Clone, Serialize, Deserialize, Default, JsonSchema)]
pub struct ConfigSetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_download_zip: Option<bool>,
    /// M100 T3 (`docs/milestones/M100.md`): the Spotlight donation gate —
    /// the app's indexer answers the settings toggle here and reads the
    /// honest value back through `config.get` (daemon-owned, M108).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spotlight_indexing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite_editor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify_when_focused: Option<bool>,
    /// M57 T4 (`docs/milestones/M57.md`): the preferred terminal id; an
    /// unknown registry id is rejected with `E3003` like the editor id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// M114 T1/A2 (`docs/milestones/M114.md`): the sound pipeline — the
    /// default choice for kinds without an override (`system` / `silent` /
    /// a sound file name; an unknown form is the coded `E3003`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound_default: Option<String>,
    /// M114 A2: the per-kind overrides, keyed by the `AlertKind` snake
    /// name — the settings pane sends the edited full map (an unknown key
    /// or malformed file name is the coded `E3003`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound_per_kind: Option<std::collections::BTreeMap<String, String>>,
    /// M114 T2: the rapid-repeat window in ms (a second sound for the same
    /// repo+kind inside the window stays silent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound_rate_limit_ms: Option<u64>,
    /// M117 T2 (`docs/milestones/M117.md`: "Settings to map Focus modes to
    /// policy presets"): the edited **full** Focus map — Focus mode name →
    /// preset name — the Notifications pane sends on save (the M114
    /// sound-map precedent: the full map replaces the configured one, so a
    /// removal is an absent key). An entry naming a preset that is not
    /// defined is the coded `E3003`; the accepted map applies live and
    /// persists with the rest of the section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_map: Option<std::collections::BTreeMap<String, String>>,
}

/// `config.set` result: the keys that actually changed.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConfigSetResult {
    pub changed: Vec<String>,
}

/// `config.get` result (M5 catalogue §5). M59 T2 extends it with the
/// editor catalogue (`docs/milestones/M59.md`: the settings UIs list the
/// registry editors plus the user-defined ones, each with the installed
/// flag the installation probe answers).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConfigGetResult {
    pub auto_download_zip: bool,
    /// M100 T1/T3 (`docs/milestones/M100.md`): the Spotlight donation
    /// gate the app's `SpotlightIndexer` honors — off donates nothing
    /// and deletes everything previously donated (A2). Additive read
    /// like `paused`: an older daemon omits the field and a v0.2 client
    /// ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spotlight_indexing: Option<bool>,
    pub favorite_editor: String,
    pub notify_when_focused: bool,
    pub min_working_ms: u64,
    pub editors: Vec<EditorCatalogEntry>,
    /// M92 T3 (`docs/milestones/M92.md`): the "Pause `ContextBraid`" flag,
    /// so the menu bar renders the daemon's honest state instead of a local
    /// guess (INV-15). The write side stays the v1 `update_config` shim
    /// (schema-frozen per M91); this read side is additive — an older
    /// daemon omits the field and a v0.2 client ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    /// M114 T1/A2 (`docs/milestones/M114.md`): the sound pipeline's live
    /// values — the default choice string, the per-kind overrides and the
    /// rapid-repeat window. Additive reads like `paused`: an older daemon
    /// omits them and a v0.2 client ignores them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound_default: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound_per_kind: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound_rate_limit_ms: Option<u64>,
}

/// `sound.preview` params (M114 T2, `docs/milestones/M114.md`: "In-app
/// preview in settings"): the alert kind the settings picker wants to hear.
/// The kind is the `AlertKind` snake name; an unknown name is the `E3004`
/// params rejection.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SoundPreviewParams {
    pub kind: String,
}

/// `sound.preview` result: the resolved sound the daemon stamped onto the
/// preview banner it just delivered — the settings UI shows exactly what
/// the user will hear (A2: the per-kind/policy choice is the daemon's, not
/// a local guess).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SoundPreviewResult {
    /// The echoed alert kind.
    pub kind: String,
    /// The resolved sound (the payload-JSON form the app renders:
    /// `"system"`, `"silent"` or `{"named": "<file>"}`).
    pub sound: braid_model::config_notify::NotificationSound,
}

/// One editor of the settings catalogue (M59 T2): a registry entry or a
/// user-defined `[editors.custom]` editor with the probe's installed flag.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EditorCatalogEntry {
    /// Stable id (registry id or custom slug).
    pub id: String,
    /// User-facing display name.
    pub label: String,
    /// True when the installation probe finds the editor on this machine.
    pub installed: bool,
    /// True for the user-defined editors.
    pub custom: bool,
}

// Mechanical M1 A3 split: the tail items live in `v2_catalogue.rs`; the
// public paths are unchanged via the re-export.
#[path = "v2_catalogue.rs"]
mod v2_catalogue;
pub use v2_catalogue::*;

// M96 (`docs/milestones/M96.md`): the `config.describe` method — the
// settings panes' honest read over the M14 layered loader. Own file for
// the M1 A3 source budget, re-exported here like the other catalogue
// groups so the wire stays one namespace.
#[path = "v2_config.rs"]
mod v2_config;
pub use v2_config::*;

// M97 (`docs/milestones/M97.md`): the `permissions.describe` method — the
// permissions center's honest read over the M60 permission seam. Own file
// for the M1 A3 source budget, re-exported here like the other catalogue
// groups so the wire stays one namespace.
#[path = "v2_permissions.rs"]
mod v2_permissions;
pub use v2_permissions::*;

// M98 (`docs/milestones/M98.md`): the `shortcuts.*` family — the
// shortcuts pane's honest read (`shortcuts.describe`) and its per-binding
// write seam (`shortcuts.set`). Own file for the M1 A3 source budget,
// re-exported here like the other catalogue groups so the wire stays one
// namespace.
#[path = "v2_shortcuts.rs"]
mod v2_shortcuts;
pub use v2_shortcuts::*;

// M23 (`docs/milestones/M23.md`): the compatibility engine lives in
// `crate::v2_compat` (own file for the M1 A3 source budget) and is
// re-exported here so clients reach everything handshake-related through
// the `v2` module.
pub use crate::v2_compat::{
    CompatMatrix, CompatibilityStatus, CompatibilityVerdict, ComponentCompat, DAEMON_COMPONENT,
    EvaluatorIdentity, PeerIdentity, compare_versions, evaluate_compatibility,
};

// M48 (`docs/milestones/M48.md`): the daemon-assisted artifact fetch —
// own file for the M1 A3 source budget, re-exported here like the compat
// engine so the wire stays one namespace.
pub use crate::v2_zip_fetch::{
    MAX_ZIP_FETCH_FIELD_LEN, ZipFetchDecline, ZipFetchParams, ZipFetchReceipt, ZipFetchResult,
};

// M182 (`docs/milestones/M182.md`): the CI-failure-to-agent-loop methods —
// own file for the M1 A3 source budget, re-exported here like the other
// catalogue groups so the wire stays one namespace.
pub use crate::v2_ci_loop::{
    CiLoopBindParams, CiLoopConfirmParams, CiLoopConfirmResult, CiLoopResumeParams,
    CiLoopStatusParams, CiLoopStatusResult, CiLoopStopParams, MAX_CI_LOOP_FIELD_LEN,
};

// M184 (`docs/milestones/M184.md`): the prompt-hook report — own file for
// the M1 A3 source budget, re-exported here like the other catalogue
// groups so the wire stays one namespace.
pub use crate::v2_shell::{MAX_SHELL_REPORT_FIELD_LEN, ShellReportParams, ShellReportResult};

// M95 (`docs/milestones/M95.md`): the `pack.build` method — own file for
// the M1 A3 source budget, re-exported here like the other catalogue
// groups so the wire stays one namespace.
pub use crate::v2_pack::{PackBuildParams, PackBuildResult};

// M132 (`docs/milestones/M132.md`): the `artifact.*` catalogue methods —
// own file for the M1 A3 source budget, re-exported here like the other
// catalogue groups so the wire stays one namespace. M139 extends the
// group with the inbox UI's verbs (preview/path/open/reveal/export).
pub use crate::v2_artifacts::{
    ArtifactApplyParams, ArtifactApplyPlanEntry, ArtifactApplyResult, ArtifactDiscardParams,
    ArtifactDiscardResult, ArtifactExportParams, ArtifactExportResult, ArtifactGetParams,
    ArtifactGetResult, ArtifactListParams, ArtifactListResult, ArtifactOpenParams,
    ArtifactOpenResult, ArtifactPathParams, ArtifactPathResult, ArtifactPreviewEntry,
    ArtifactPreviewParams, ArtifactPreviewResult, ArtifactRevealParams, ArtifactRevealResult,
    DEFAULT_ARTIFACT_LIST_LIMIT, MAX_ARTIFACT_LIST_LIMIT, MAX_ARTIFACT_PREVIEW_ENTRIES,
    MAX_ARTIFACT_PREVIEW_TEXT_BYTES, MAX_ARTIFACT_WIRE_FIELD_LEN,
};

// M152 (`docs/milestones/M152.md`): the `note.*` / `bookmark.*` catalogue
// methods — own file for the M1 A3 source budget, re-exported here like
// the other catalogue groups so the wire stays one namespace.
pub use crate::v2_notes::{
    BookmarkDeleteParams, BookmarkDeleteResult, BookmarkPutParams, BookmarkPutResult,
    DEFAULT_NOTE_LIST_LIMIT, MAX_BOOKMARK_LABEL_LEN, MAX_BOOKMARK_TARGET_LEN, MAX_NOTE_BODY_BYTES,
    MAX_NOTE_FIELD_LEN, MAX_NOTE_LIST_LIMIT, NoteDeleteParams, NoteDeleteResult, NoteExportParams,
    NoteExportResult, NoteListParams, NoteListResult, NotePutParams, NotePutResult,
    NoteSearchParams, NoteSearchResult,
};

// M156 (`docs/milestones/M156.md`): the `storage.*` catalogue methods —
// own file for the M1 A3 source budget, re-exported here like the other
// catalogue groups so the wire stays one namespace.
pub use crate::v2_storage::{
    MAX_STORAGE_FACTS, MAX_STORAGE_TOKEN_LEN, PendingCleanup, StorageCleanupApplyParams,
    StorageCleanupApplyResult, StorageCleanupPreviewParams, StorageCleanupPreviewResult,
    StorageExportParams, StorageExportResult, StorageUndoParams, StorageUndoResult,
    StorageUsageParams, StorageUsageResult, StorageWipeParams, StorageWipeResult, WipedCategory,
};

// M159 (`docs/milestones/M159.md`): the `queue.*` catalogue methods — the
// review queue's triage surface (list/view/decide) — own file for the M1
// A3 source budget, re-exported here like the other catalogue groups so
// the wire stays one namespace.
pub use crate::v2_review_queue::{
    DEFAULT_QUEUE_LIST_LIMIT, MAX_QUEUE_BATCH, MAX_QUEUE_LIST_LIMIT, QueueCounts,
    QueueDecideParams, QueueDecideResult, QueueDecisionOutcome, QueueDiffStats, QueueDiffSummary,
    QueueListParams, QueueListResult, QueueReviewSummary, QueueViewParams, QueueViewResult,
};
