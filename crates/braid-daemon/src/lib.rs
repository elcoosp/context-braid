//! `braidd` daemon library: session state, dashboard building, notification
//! policy, the Raycast menu-bar refresh hook and the Unix-socket IPC server.
//!
//! Split out of the former `crates/braid/src/main.rs` by the workspace
//! restructure (`docs/milestones/M1.md`). Per `docs/milestones/M2.md` the
//! platform capabilities are injected as `Arc<dyn …>` handles, so every
//! policy path here is testable with `FakePlatform` and no `#[cfg(test)]`
//! stubs remain.
//!
//! Since M7 (`docs/milestones/M7.md`) the socket serves both wire modes on
//! one listener: the protocol v2 envelope router (`protocol_v2`, the M5/M6
//! contract) and the legacy v1 shim, selected per connection by the first
//! line (`docs/protocol/v2.md` §8). Since M9 (`docs/milestones/M9.md`) every
//! connection is peer-audited (`state::PeerAudit`), foreign peers are
//! refused with the spec's `E2001` and every routed request passes the
//! per-role capability matrix (`scopes`).
//!
//! Since M10 (`docs/milestones/M10.md`) the daemon core is a supervised
//! actor system (`actors`): the registry actor owns `DaemonState`
//! exclusively (no shared state lock), the effects executor performs focus/
//! push/persist I/O off the actor loop, and `Daemon` owns the graceful
//! shutdown path (drain, persist, remove socket) plus the watchdog
//! heartbeat.

rust_i18n::i18n!();

/// The M179 built-in action library (`docs/milestones/M179.md`): a
/// curated set of actions resolved from the M178 `ActionRef`, with a
/// per-rule enablement gate for restricted actions (A2) and a
/// capability check (T2). Reusable across CLI, UI and plugins (T3).
pub mod actions;
pub mod actors;
pub mod agent_sessions;
pub mod agents;
pub mod alert_delivery;
/// The M185 session-analytics collector (`docs/milestones/M185.md`):
/// local-only analytics about sessions and turns with strict privacy
/// controls, folded from the M177 event bus.
pub mod analytics;
/// The M191 stuck-agent and anomaly detector
/// (`docs/milestones/M191.md`): heuristics over the M177 event
/// catalogue that classify stuck, rate-limited and needs-login
/// sessions and emit suggested actions, with per-session+platform
/// suppression and false-positive feedback tracking.
pub mod anomaly;
/// The M48 Safari App Group rendezvous (`docs/milestones/M48.md`): the
/// daemon publishes its protocol-v2 socket into the app's shared container
/// so the sandboxed Safari extension can resolve it (INV-10).
pub mod app_group;
/// The M111 app-first notification routing (`docs/milestones/M111.md`): the
/// delivery tail rides the authenticated client channel while an app is
/// subscribed; the platform helper stays the no-app fallback (T1).
pub mod app_notify;
/// The M132 `artifact.*` wire methods (`docs/milestones/M132.md`): the
/// protocol surface for the M131 artifact store — the catalogue reads and
/// the user-action discard, served off the private run dir (INV-01).
pub mod artifacts_wire;
pub mod asp;
pub mod assembly;
pub mod catalogue;
pub mod chaos;
pub mod chaos_scenarios;
/// The M182 CI-failure-to-agent loop (`docs/milestones/M182.md`):
/// assembles a failure context pack and proposes sending it to the
/// owning agent session with one confirmation, behind a loop guard
/// (max attempts, cooldown, stop switch) with fix-success metrics.
pub mod ci_loop;
/// The M182 wire-up (`docs/milestones/M182.md`): the daemon-owned
/// service that feeds the [`ci_loop`] engine from the dashboard
/// assembly's branch-CI observations and serves the `ci_loop.*` methods
/// (T1 detection, T2 guard surface, T3 fix-success ledger).
pub mod ci_loop_service;
/// The M153 CLI turn-boundary capture seam (`docs/milestones/M153.md`):
/// ASP turn boundaries become reviewable patch artifacts.
pub mod cli_capture;
pub mod codec;
pub mod commands;
/// The M187 outcome-linked comparison join (`docs/milestones/M187.md`
/// T1): folds the M185 collector records and the artifact store's
/// review/publish facts into the pure `braid_model::compare` engine's
/// sample rows (all-repo and per-repo scopes).
pub mod compare;
pub mod config_watch;
pub mod crash;
pub mod dispatch;
pub mod doctor;
pub mod download;
pub mod drop_auth;
pub mod drop_compat;
pub mod drop_inbox;
pub mod drop_ingestor;
pub mod drop_prompt;
pub mod drop_relay;
pub mod drop_scheduler;
pub mod drop_settings;
pub mod drop_transport;
pub mod drop_upload;
pub mod editor_agents;
/// The M177 event bus (`docs/milestones/M177.md`): a typed, persisted,
/// replayable internal event stream — bounded broadcast ring plus
/// durable cursor replay over the `braid_store::BraidStore` event log.
pub mod event_bus;
pub mod insights;
/// The M152 `note.*` / `bookmark.*` wire methods
/// (`docs/milestones/M152.md`): the protocol surface for the session-notes
/// store — the honest reads and the user actions over the
/// `braid_store::NoteService`, served off the private run dir (INV-01).
pub mod notes_wire;
/// The M95 `pack.build` wire method (`docs/milestones/M95.md`; the
/// artifacts_wire shape: public handler, injectable nowhere — the M145
/// builder is the in-process seam).
pub mod pack_wire;
/// The M159 `queue.*` wire methods (`docs/milestones/M159.md`): the
/// review queue's triage surface — the derived queue over the artifact
/// store in the T1 order, the time-boxed review payload and the batch
/// decide verbs, served off the private run dir (INV-01).
pub mod review_queue_wire;
/// The M142 T3 daemon-side review triggers (`docs/milestones/M142.md`):
/// the opt-in worker over the M177 event bus — `artifact.applied` /
/// `artifact.received` events start the review loop for artifacts that
/// carry an apply mapping; everything else defers or skips with a
/// visible reason.
pub mod review_triggers;
/// The M96 T2 slice-2 settings-catalogue reads (`docs/milestones/M96.md`):
/// `platforms.catalogue` and `notifications.policies` — the settings
/// panes' registry-catalogue and policy-preview surfaces.
pub mod settings_catalogue;
/// The M156 background janitor (`docs/milestones/M156.md` T2): the
/// policy-watched storage pass — scan, plan, execute, purge.
pub mod storage_janitor;
/// The M156 `storage.*` wire methods (`docs/milestones/M156.md`): the
/// retention/cleanup protocol surface over the real scan/executor seams.
pub mod storage_wire;
/// The M48 daemon-assisted artifact fetch (`docs/milestones/M48.md`).
pub mod zip_fetch;

/// The M151 fan-out runner (`docs/milestones/M151.md`): dispatches the
/// planned packs through the composer-delivery seam, ingests the results
/// as comparable artifacts and executes the pick-winner flow (branch
/// with provenance, the others archived).
pub mod fanout;

/// The M116 attention inbox (`docs/milestones/M116.md`): the
/// `AttentionItem{session, reason, since, state}` queue — raises ride the
/// delivery tail, auto-resolve rides the focus/resume/session-end
/// triggers, ack/snooze arrive over `inbox.ack`/`inbox.snooze`, snoozed
/// items return on time (A1), and the jump consumes the same shared order
/// the `inbox.list` displays (A2/T3) with every transition persisted and
/// published as `inbox.changed`.
pub mod attention_inbox;
pub mod focus_commands;
/// The M117 Focus-mode policy-preset switch (`docs/milestones/M117.md`) —
/// the daemon half of the Focus Filter seam: `notifications.focus`
/// applies/clears the live overlay on the notification config and every
/// decision path reads the switched set from the one computation point.
pub mod focus_mode;
/// The M67 watched-engine invalidation worker (`docs/milestones/M67.md`).
pub mod git_watch;
pub mod learning_commands;
pub mod logging;
/// The M207 multi-Mac sync engine (`docs/milestones/M207.md`) — the
/// pairing/PSK handshake, the encrypted session channel, the wire
/// transport seam and the anti-entropy engine over the M207 LWW merge.
pub mod macsync;
/// The M190 embedding-signal daemon seam (`docs/milestones/M190.md`):
/// the incremental per-repo vocabulary-embedding index behind the
/// `[matching].embedding_signal` opt-in, feeding the M69 scorer a weak
/// topical channel (off by default).
pub mod match_embedding;
/// The M197 MCP client bridge for rules (`docs/milestones/M197.md`):
/// the `mcp.call` action executor over the `[mcp]` config section —
/// allow-listed tools only (A1), outputs carried as data (A1/T3),
/// graceful denials (A2), stdio/HTTP transports behind the
/// [`mcp_bridge::McpClient`] seam.
pub mod mcp_bridge;
pub mod metrics;
/// The M115 notification lifecycle (`docs/milestones/M115.md`): the
/// live-notification ledger and the withdrawal triggers — focus, resume,
/// mute and session end clear delivered banners through the notifier
/// (A1), transient kinds expire (T2), and every withdrawal names its
/// stable reason on the wire and in the metric catalogue.
pub mod notification_lifecycle;
/// The M110 notification policy gate (`docs/milestones/M110.md` T2/T3):
/// the daemon half of the engine — the bounded decision log, rate
/// windows, digest buffer and escalation state every delivery path
/// routes its notifications through.
pub mod notify_policy;
/// The M97 permissions center's describe seam (`docs/milestones/M97.md`):
/// the fresh probe run → the `permissions.describe` answer — the
/// per-permission catalogue (status, why, what stops working, deep link)
/// and the stale-grant flag against the M22 update state.
pub mod permissions_describe;
/// The M97 grant ledger (`docs/milestones/M97.md` T2): the persisted
/// "last observed granted" record beside the update state, so a grant
/// confirmed before an update is distinguishable from one confirmed
/// after it (positive evidence only, atomic write).
pub mod permissions_ledger;
/// The M202 actions extension point (`docs/milestones/M202.md` T2):
/// plugin-declared actions ride the M179 action library behind the
/// same `Action` seam as the built-ins, gated by the plugin host.
pub mod plugin_actions;
/// The M202 plugin runtime (`docs/milestones/M202.md` T1/T3/T4): the
/// out-of-process, capability-gated plugin host — manifests declaring
/// events/actions/network hosts/filesystem scopes, subprocess JSON-RPC
/// behind the [`plugins::PluginTransport`] seam, consent prompts, kill
/// switch, quarantine and per-plugin metrics, and T4 protocol-version
/// negotiation with the local API.
pub mod plugins;
pub mod protocol_v2;
/// The M193 usage-limit/rate-limit seam (`docs/milestones/M193.md`):
/// the daemon-side twin of [`braid_model::rate_limit`] — banner scan on
/// the sync path, the once-per-reset notification (T2/A2) and the local
/// schedule persistence (T3).
pub mod rate_limit;
pub mod receipts;
/// M209 (`docs/milestones/M209.md`): remote-reporter ingress.
pub mod remote_ingress;
pub mod repo_alerts;
pub mod repo_watch;
mod role_binding;
/// The M178 rules engine (`docs/milestones/M178.md`): a declarative
/// trigger → condition → action engine with dry-run, audit and safe
/// defaults, evaluated against the M177 event catalogue.
pub mod rules_engine;
/// The M180 action sandboxing and permission prompts
/// (`docs/milestones/M180.md`): declared capabilities, first-run
/// confirmation, constrained shell execution and escape-attack
/// defence (argument injection, PATH tricks).
pub mod sandbox;
/// The M183 time, Focus and calendar-aware context gate
/// (`docs/milestones/M183.md`): injects a `FocusCalendarProvider` as
/// `Arc<dyn …>` (the M2 platform seam), reads a privacy-safe snapshot
/// at the deterministic clock, and gates the M178 rules engine's
/// firings with the T2 condition set (`in_meeting()`,
/// `focus_is("Work")`, `after("18:00")`), denying gracefully on a
/// revoked calendar/Focus grant (A2).
pub mod schedule;
pub mod scopes;
/// The M189 semantic-search seam (`docs/milestones/M189.md`): the
/// daemon-side twin of [`braid_store::search`]. The [`SearchGuard`]
/// injects a [`SearchIndex`](braid_store::search::SearchIndex) as
/// `Arc<…>` (the M2 platform seam), routes index/query/delete calls
/// through the observability seam, and exposes the bulk-ingest path the
/// A1 100 k-document bench drives; the FTS5 lexical index, the
/// deterministic Jaccard re-ranker (T1) and the source-delete path (A2)
/// live in the store.
///
/// [`SearchGuard`]: search::SearchGuard
pub mod search;
pub mod server;
pub mod session;
pub mod session_caches;
/// The M184 shell-integration and command-completion-tracking daemon
/// (`docs/milestones/M184.md`): zsh/fish/bash prompt hooks installed
/// via `braid integrate shell` with backup/uninstall, plus a command
/// tracker that raises one notification per long command completed in
/// an unfocused terminal.
pub mod shell;
/// The M98 shortcuts pane's describe seam (`docs/milestones/M98.md`): the
/// action catalogue (ids, A1 locale keys, help sentences, T3 Raycast
/// instructions), the effective `[shortcuts]` bindings and the section's
/// validation problems — the read the app's hotkey service feeds on.
pub mod shortcuts_describe;
/// M165 T1 (`docs/milestones/M165.md`): the reliability SLOs `braid stats`
/// exposes and the reconnect tracker feeding them.
pub mod slo;
pub mod snapshot;
pub mod soak;
/// The M114 sound pipeline (`docs/milestones/M114.md`): the per-kind sound
/// resolution and the rapid-repeat gate behind the stamped payload — the
/// config chooses, the daemon decides, every front-end renders.
pub mod sound;
/// The M194 daemon join (`docs/milestones/M194.md`): the read-only fold
/// of the durable provenance/ledger/session rows into the standup
/// engine's input — local store reads only (A2), titles-only session
/// parsing (A1).
pub mod standup;
pub mod state;
pub mod state_ops;
pub mod state_timing;
pub mod subscription;
/// The M192 proactive-suggestions advisor with fatigue controls
/// (`docs/milestones/M192.md`): injects `SuggestionSource`s as
/// `Arc<dyn …>` (the M2 platform seam), folds every source's
/// candidates through the fatigue state machine, and admits the rare,
/// explainable suggestions the daemon surfaces — per-type budgets,
/// cooldowns, learn-from-dismissals and the global weekly cap (A1:
/// ≤ 2/week) plus the global off switch (T1).
pub mod suggestions;
/// The M188 on-device summarization seam (`docs/milestones/M188.md`
/// T1/T2/T3): the daemon-side twin of [`braid_model::summarize`]. The
/// [`Summarizer`] injects a [`ModelRuntime`](braid_model::summarize::ModelRuntime)
/// as `Arc<dyn …>` (the M2 platform seam), enforces the strict opt-in
/// gate (T1) before any inference runs (A1: "no inference runs" while
/// off), and produces a title/handoff/digest summary over user-approved
/// metadata within the token budget (T2); the heuristic fallback (T3)
/// backs every path until the real Foundation/MLX/llama runtime lands.
///
/// [`Summarizer`]: summarize::Summarizer
pub mod summarize;
pub mod sync;
pub mod sync_helpers;
pub mod terminal_editors;
pub mod turn;
pub mod update;

/// Renders a localized daemon-owned user-visible string (notifications,
/// INV-07): the `CONTEXT_BRAID_LOCALE` override wins, else English.
#[must_use]
pub fn localized_text(key: &str) -> String {
    let locale = std::env::var("CONTEXT_BRAID_LOCALE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en".to_string());
    _rust_i18n_translate(&locale, key).to_string()
}

pub use actors::daemon::{ActorSet, Daemon, RegistryHandle};
pub use actors::supervisor::ActorHealth;
pub use agents::AgentEventsHandle;
pub use dispatch::dispatch_ipc_message;
pub use protocol_v2::SessionConfig;
pub use scopes::role_allows;
pub use server::{run_daemon, run_daemon_with_options};
pub use session::{AlertDedup, BindingCache, TabKey, TabSessionCache};
pub use snapshot::{DashboardSnapshot, RefreshPolicy, SnapshotStore, dashboard_offlock};
pub use state::{CAPTURE_EVENT_CAP, DaemonState, PeerAudit};
pub use sync::process_sync_tabs;
