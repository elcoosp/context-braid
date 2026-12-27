//! Capability scopes and peer admission (M9 T2/T3, `docs/milestones/M9.md`):
//! the transport-security authorization seam.
//!
//! M9 T3: "Introduce capability scopes per role (e.g. extension: `tab.sync`,
//! `tab.focus.ack`; raycast/cli/app: full read + user actions; plugin:
//! declared set); enforce in the router." The matrix below is the single
//! source of truth the v2 router consults for every request; REQ-012's
//! plugin `repo.*` rule is its special case.
//!
//! M9 T2: "Verify `peer_cred()` uid == euid on every accepted connection;
//! record peer pid and executable path for audit; refuse others with
//! `E2001`." [`decide_admission`] is the fail-closed predicate and
//! [`peer_refusal_line`] the wire reply to a refused peer.

use crate::protocol_v2::codes;
use braid_proto::v2::ClientRole;

/// One grantable capability (M9 T3). Roles hold sets of these; every v2
/// catalogue method requires exactly one (protocol-level methods require
/// none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// Read-only visibility: `dashboard.get`, `config.get`.
    Read,
    /// Delta subscriptions: `dashboard.subscribe` / `dashboard.unsubscribe`.
    Subscribe,
    /// Sensing uploads: `tab.sync`, `tab.notify_focused`.
    Sense,
    /// User actions: `tab.focus`, `repo.open`, `repo.mute`, `repo.set_root`.
    Act,
    /// Configuration writes: `config.set`.
    Configure,
    /// Operator diagnostics: `metrics.get` (M17 T2 hidden debug endpoint —
    /// held by the local operator roles only, never by extensions/plugins).
    Debug,
    /// Agent status reporting: `asp.report` (M54 T3 — held by the roles a
    /// CLI agent or script speaks with; browser-facing cockpit roles only
    /// read, they never fabricate agent states).
    Report,
    /// Notification-delivery subscription: `notify.subscribe` (M111 T1 —
    /// the native app's authenticated channel receives `notify.deliver`
    /// pushes; browser-facing cockpit roles never impersonate the
    /// notification surface).
    Deliver,
}

/// The capabilities each role holds (M9 T3):
///
/// * `extension` — sensing only (`tab.sync`, `tab.notify_focused`); the
///   extension's read path is the host subscription, not IPC reads.
/// * `raycast` — full read, subscriptions, user actions and config writes.
/// * `cli` — the raycast set plus the M17 operator diagnostics
///   (`metrics.get`): the debug endpoint stays off the browser-facing roles.
/// * `app` — the `cli` set plus the M111 notification-delivery
///   subscription (`notify.subscribe`): the authenticated channel the
///   native app's notification surface rides.
/// * `plugin` — the conservative declared set: read and subscribe, never
///   user actions or config writes (generalizes M7 REQ-012). Per-plugin
///   negotiated sets arrive with the plugin architecture (M202).
#[must_use]
pub fn role_capabilities(role: ClientRole) -> &'static [Capability] {
    const FULL: &[Capability] = &[
        Capability::Read,
        Capability::Subscribe,
        Capability::Sense,
        Capability::Act,
        Capability::Configure,
    ];
    /// The operator set the `cli` role holds — everything except the M111
    /// notification-delivery subscription, which is the native app's
    /// surface.
    const OPERATOR: &[Capability] = &[
        Capability::Read,
        Capability::Subscribe,
        Capability::Sense,
        Capability::Act,
        Capability::Configure,
        Capability::Debug,
        Capability::Report,
    ];
    /// The `app` role: the operator set plus the M111 delivery
    /// subscription (T1).
    const APP: &[Capability] = &[
        Capability::Read,
        Capability::Subscribe,
        Capability::Sense,
        Capability::Act,
        Capability::Configure,
        Capability::Debug,
        Capability::Report,
        Capability::Deliver,
    ];
    match role {
        ClientRole::Extension => &[Capability::Sense],
        ClientRole::Raycast => FULL,
        ClientRole::Cli => OPERATOR,
        ClientRole::App => APP,
        ClientRole::Plugin => &[Capability::Read, Capability::Subscribe],
    }
}

/// The capability a v2 catalogue method requires. Protocol-level methods
/// (`session.*`) and unknown methods return `None`: unknown methods keep the
/// router's `E3002` answer, so the scope gate never masks method-existence
/// errors (REQ-010).
fn required_capability(method: &str) -> Option<Capability> {
    match method {
        // M68 T1/T4 (`docs/milestones/M68.md`): worktree reads are Read
        // like the other catalogue reads.
        // M83 T3 (`docs/milestones/M83.md`): the diff service serves
        // repository content reads — Read scope like the other reads.
        // M85 T3 (`docs/milestones/M85.md`): the health report is the
        // badge data source — a read like the other catalogue reads.
        // M68 T1/T4 (`docs/milestones/M68.md`): worktree reads are Read
        // like the other catalogue reads. M83 T3: the diff service serves
        // repository content reads — Read scope like the other reads.
        // M85 T3: the health report is the badge data source — a read like
        // the other catalogue reads. M71 T2: the project reads join the
        // read scope. M72 T4: the session reads are Read; the archive
        // lifecycle is a user action (Act).
        // M70 T2/T3 (`docs/milestones/M70.md`): the learning settings
        // reads join the read scope.
        "dashboard.get" | "config.get" | "repo.list" | "worktree.list" | "diff.get"
        | "repo.health" | "project.list" | "project.suggest" | "session.list" | "session.get"
        // M95 T1 (`docs/milestones/M95.md`): the turn timeline is the
        // detail view's read seam — metadata only, like `session.get`.
        | "session.timeline"
        // M95 T2: the "copy context pack" action exports repository
        // content — a read like `diff.get` (the M145 builder, no writes).
        | "pack.build"
        | "learning.list" | "learning.export"
        // M182 (`docs/milestones/M182.md`): the loop status is a read like
        // the other explain surfaces (bind/confirm/stop/resume below stay
        // user actions).
        | "ci_loop.status"
        // M132 (`docs/milestones/M132.md`): the artifact catalogue reads —
        // the M131 store's honest list/get surface (the discard below is
        // the user action).
        // M139 (`docs/milestones/M139.md`): the inbox UI's bounded preview
        // payload and the stored-path read (copy/drag-out) are reads too —
        // neither mutates anything (the file actions below are the Act).
        | "artifact.list" | "artifact.get" | "artifact.preview" | "artifact.path"
        // M152 (`docs/milestones/M152.md`): the session-notes reads — the
        // anchored list plus the A1 search (the put/delete/export and the
        // bookmark actions below are the user actions).
        | "note.list" | "note.search"
        // M96 T2 slice 2 (`docs/milestones/M96.md`): the settings panes'
        // catalogue reads — the M35 platform registry (`platforms.catalogue`)
        // and the M110 policy preview (`notifications.policies`) join the
        // read scope like `config.get`. M96 slice 3 (T4): `config.export`
        // is a read too — the effective document the describe renders,
        // served like the other settings reads.
        // M97 (`docs/milestones/M97.md`): the permissions center's
        // `permissions.describe` is a read like the other describe
        // surfaces — the tri-state probe answer never mutates anything
        // (the ledger refresh is observational bookkeeping, not a user
        // action).
        | "platforms.catalogue" | "notifications.policies" | "config.export"
        // M98 (`docs/milestones/M98.md`): the shortcuts pane's describe is
        // a read like the other describe surfaces — the catalogue and the
        // effective `[shortcuts]` bindings never mutate anything.
        // M116 T2 (`docs/milestones/M116.md`): the attention inbox's list
        // is a read like the other catalogue reads (the ack/snooze below
        // are the user actions).
        | "permissions.describe" | "shortcuts.describe" | "inbox.list"
        // M159 (`docs/milestones/M159.md`): the review queue's reads join
        // the matrix — the triage list and the time-boxed review payload
        // are reads like the other catalogue reads (the decide verbs
        // below are the user actions).
        | "queue.list" | "queue.view"
        // M156 (`docs/milestones/M156.md`): the storage view's read —
        // the per-category usage and the cleanup preview are reads like
        // the other describe surfaces (the apply/undo/export below are
        // the user actions; the preview never mutates anything).
        | "storage.usage" | "storage.cleanup.preview" => {
            Some(Capability::Read)
        }
        "dashboard.subscribe" | "dashboard.unsubscribe" => Some(Capability::Subscribe),
        // M111 T1 (`docs/milestones/M111.md`): the notification-delivery
        // subscription is the native app's authenticated channel — the app
        // role only.
        // M114 T2 (`docs/milestones/M114.md`): the settings window's sound
        // preview delivers a banner through the same channel — the app role
        // holds Deliver exactly for the notify surfaces it drives.
        "notify.subscribe" | "sound.preview" => Some(Capability::Deliver),
        "tab.sync" | "tab.notify_focused" => Some(Capability::Sense),
        // M66 T3 (`docs/milestones/M66.md`): catalogue reads are Read; pin
        // mutations are user actions (Act) like the other repo.* verbs.
        // M68: worktree create/remove/prune/open are user actions too.
        // M71 T2: project set/remove/mute mutate user data (Act).
        "tab.focus" | "repo.open" | "repo.mute" | "repo.set_root" | "repo.add" | "repo.remove"
        | "worktree.create" | "worktree.remove" | "worktree.prune" | "worktree.open"
        | "project.set" | "project.remove" | "project.mute" | "session.archive"
        // M116 T2 (`docs/milestones/M116.md`): the inbox triage actions are
        // user actions — the E ack and the S snooze mutate the queue (the
        // inbox.list read above stays a read).
        | "inbox.ack" | "inbox.snooze"
        // M117 A1 (`docs/milestones/M117.md`): the Focus Filter intent's
        // apply/revert switches the live notification policy set — a user
        // action like the M91 pause gate and the inbox triage above (the
        // map *editing* stays Configure over `config.set`).
        | "notifications.focus"
        // M95 T2: the detail view's "apply artifact" action — the M140
        // pipeline writes a worktree and records the mapping (Act, the
        // `artifact.discard` precedent). M70 T1/T3: the correction actions
        // (pin/unpin) mutate the matching state; alias delete,
        // reset-learning and the import are the settings writes — all user
        // actions like repo.mute. M132: the artifact discard/apply are the
        // user actions (INV-12: reversible-by-default lives on the
        // retention window; the state move itself is the Act).
        // M139: the inbox file actions ride the daemon's opener seam and
        // the Downloads-directory export — user actions like the discard
        // (the destination is never a peer-supplied path, INV-10).
        | "learning.correct" | "learning.unpin" | "learning.alias_remove"
        | "learning.reset" | "learning.import" | "artifact.discard"
        | "artifact.apply" | "artifact.open" | "artifact.reveal"
        | "artifact.export"
        // M152 (`docs/milestones/M152.md`): the session-notes user
        // actions — the save/edit and removal, the T2 session export
        // (the daemon's Downloads directory, never a peer path) and the
        // T1 bookmark bookkeeping (the list/search reads above stay
        // reads).
        | "note.put" | "note.delete" | "note.export"
        | "bookmark.put" | "bookmark.delete"
        // M156 (`docs/milestones/M156.md`): the cleanup apply/undo and
        // the whole-store export are user actions (INV-12: the apply is
        // previewable and undo-windowed; the export writes the daemon's
        // Downloads directory — the peer never names a path).
        | "storage.cleanup.apply" | "storage.undo" | "storage.export"
        // M163 (`docs/milestones/M163.md`): the Privacy pane's delete-all
        // is the most destructive user action the wire serves — Act, and
        // only with the params' explicit `confirm` flag (the method
        // refuses without it; the usage read above is the preview).
        | "storage.wipe"
        // M182/M184 (`docs/milestones/M182.md`, `docs/milestones/M184.md`):
        // the CI-loop lifecycle actions mutate the automation queue —
        // user actions like the inbox triage above.
        // M159 (`docs/milestones/M159.md`): the review queue's decide verbs
        // are the one-key triage actions — apply (the M140 pipeline),
        // discard (the M132 lifecycle move) and run tests (the M142 loop)
        // mutate the artifact store (the list/view reads above stay
        // reads; INV-12's confirm gates ride the apply params verbatim).
        | "ci_loop.bind" | "ci_loop.confirm" | "ci_loop.stop" | "ci_loop.resume"
        | "queue.decide" => {
            Some(Capability::Act)
        }
        "config.root_options.set" | "config.set" | "config.import" | "config.reset"
        | "shortcuts.set" => {
            Some(Capability::Configure)
        }
        "metrics.get" => Some(Capability::Debug),
        // M54 T3: only the operator roles (cli/app) report agent states —
        // `docs/asp.md` §5. M184 (`docs/milestones/M184.md`): the prompt
        // hooks report through the same scope (the hook runs as the
        // `cli` role, which holds it).
        "asp.report" | "shell.report" => Some(Capability::Report),
        _ => None,
    }
}

/// Whether `method` is in the v2 catalogue (capability-gated or protocol
/// level). The M17 IPC-latency instrumentation only times catalogue methods,
/// so a client-invented method string can never become a metric label (M17
/// A3: no user content in metric identity).
#[must_use]
pub fn is_catalogue_method(method: &str) -> bool {
    required_capability(method).is_some() || method.starts_with("session.")
}

/// Whether a session with `role` may call `method` (the M9 T3 router gate).
/// Protocol-level methods (`session.*`) and unknown methods are scope-free
/// regardless of role state, so the handshake (`E2002`) and method-existence
/// (`E3002`) gates keep their meaning. Capability-gated methods require a
/// role that holds the capability — a handshake-less session is denied.
#[must_use]
pub fn role_allows(role: Option<ClientRole>, method: &str) -> bool {
    match required_capability(method) {
        None => true,
        Some(capability) => role.is_some_and(|r| role_capabilities(r).contains(&capability)),
    }
}

/// Peer admission decision (M9 T2): `Allow`, or `Refuse` with the M5
/// registry code to answer (`2001` peer credential mismatch).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// Verified own-user peer.
    Allow,
    /// Refused with the carried registry code.
    Refuse(u16),
}

/// Fail-closed peer admission (M9 T2): only a verified own-uid peer is
/// admitted. Unverifiable credentials are refused exactly like foreign ones —
/// a connection whose uid cannot be proven to equal the euid never reads a
/// protocol byte.
#[must_use]
pub fn decide_admission(peer_uid: Option<u32>, euid: u32) -> Admission {
    match peer_uid {
        Some(uid) if uid == euid => Admission::Allow,
        _ => Admission::Refuse(codes::PEER_CREDENTIAL),
    }
}

/// The single-line JSON refusal sent to a refused peer before the socket
/// closes (M9 T2: "refuse others with `E2001`"). The legacy `type`-tagged
/// error shape is used because the wire mode is not yet known when the
/// admission check runs (the daemon refuses before reading any byte).
#[must_use]
pub fn peer_refusal_line() -> String {
    serde_json::json!({
        "type": "error",
        "code": codes::PEER_CREDENTIAL,
        "message": "peer credential mismatch: only the owning user may connect (E2001)",
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::{
        Admission, Capability, decide_admission, required_capability, role_allows,
        role_capabilities,
    };
    use braid_proto::v2::ClientRole;

    /// M9 T3: the role table matches the plan's example grants; M17 T2 adds
    /// the operator-only `Debug` capability for `metrics.get`.
    #[test]
    fn role_capability_table_matches_the_plan() {
        let ext = role_capabilities(ClientRole::Extension);
        assert!(
            ext.contains(&Capability::Sense) && ext.len() == 1,
            "extension senses only: {ext:?}"
        );
        for role in [ClientRole::Raycast, ClientRole::Cli, ClientRole::App] {
            let caps = role_capabilities(role);
            for expected in [
                Capability::Read,
                Capability::Subscribe,
                Capability::Sense,
                Capability::Act,
                Capability::Configure,
            ] {
                assert!(
                    caps.contains(&expected),
                    "{role:?} holds full read + user actions: {caps:?}"
                );
            }
        }
        // M17 T2: the hidden debug endpoint is operator-only.
        assert!(
            role_capabilities(ClientRole::Cli).contains(&Capability::Debug)
                && role_capabilities(ClientRole::App).contains(&Capability::Debug),
            "cli/app hold the operator diagnostics capability"
        );
        assert!(
            !role_capabilities(ClientRole::Raycast).contains(&Capability::Debug),
            "raycast stays off the debug endpoint"
        );
        // M54 T3: reporting is an operator capability — cockpit roles never
        // fabricate agent states.
        assert!(
            role_capabilities(ClientRole::Cli).contains(&Capability::Report)
                && role_capabilities(ClientRole::App).contains(&Capability::Report),
            "cli/app hold the reporter capability"
        );
        for role in [
            ClientRole::Raycast,
            ClientRole::Extension,
            ClientRole::Plugin,
        ] {
            assert!(
                !role_capabilities(role).contains(&Capability::Report),
                "{role:?} never reports agent states"
            );
        }
        let plugin = role_capabilities(ClientRole::Plugin);
        assert!(
            plugin.contains(&Capability::Read) && plugin.contains(&Capability::Subscribe),
            "plugin declared set reads and subscribes: {plugin:?}"
        );
        assert!(
            !plugin.contains(&Capability::Act) && !plugin.contains(&Capability::Configure),
            "plugin never acts or configures: {plugin:?}"
        );
        assert!(
            !plugin.contains(&Capability::Debug),
            "plugin never reaches the debug endpoint: {plugin:?}"
        );
    }

    /// M9 T3: the method table covers the whole v2 catalogue; `session.*` and
    /// unknown methods stay scope-free.
    #[test]
    fn every_catalogue_method_requires_one_capability() {
        for method in [
            "dashboard.get",
            "dashboard.subscribe",
            "dashboard.unsubscribe",
            "config.get",
            "tab.sync",
            "tab.notify_focused",
            "tab.focus",
            "repo.open",
            "repo.mute",
            "repo.set_root",
            "config.set",
            "metrics.get",
            // M54 T2: the ASP method joins the catalogue.
            "asp.report",
            // M71 T2: the project methods join the matrix.
            "project.list",
            "project.suggest",
            "project.set",
            "project.remove",
            "project.mute",
            // M72 T4: the session methods join the matrix.
            "session.list",
            "session.get",
            "session.archive",
            // M95 (`docs/milestones/M95.md`): the detail view's seams join
            // the matrix.
            "session.timeline",
            "artifact.apply",
            // M139 (`docs/milestones/M139.md`): the inbox UI's verbs join
            // the matrix (preview/path reads, open/reveal/export actions).
            "artifact.preview",
            "artifact.path",
            "artifact.open",
            "artifact.reveal",
            "artifact.export",
            "pack.build",
            // M152 (`docs/milestones/M152.md`): the session-notes family
            // joins the matrix — the list/search reads and the
            // save/delete/export + bookmark actions.
            "note.list",
            "note.search",
            "note.put",
            "note.delete",
            "note.export",
            "bookmark.put",
            "bookmark.delete",
            // M96 T2 slice 2 (`docs/milestones/M96.md`): the settings
            // window's slice-2 seams join the matrix. M96 slice 3: the
            // document write seam and restore-defaults join too.
            "config.root_options.set",
            "platforms.catalogue",
            "notifications.policies",
            "config.export",
            "config.import",
            "config.reset",
            // M97 (`docs/milestones/M97.md`): the permissions center's
            // describe joins the matrix (Read).
            "permissions.describe",
            // M98 (`docs/milestones/M98.md`): the shortcuts family joins
            // the matrix — the describe read and the per-binding write.
            "shortcuts.describe",
            "shortcuts.set",
            // M116 (`docs/milestones/M116.md`): the attention inbox family
            // joins the matrix — the list read and the triage actions.
            "inbox.list",
            "inbox.ack",
            "inbox.snooze",
            // M156 (`docs/milestones/M156.md`): the storage family joins
            // the matrix — the usage/preview reads and the
            // apply/undo/export actions.
            "storage.usage",
            "storage.cleanup.preview",
            "storage.cleanup.apply",
            "storage.undo",
            "storage.export",
            // M163 (`docs/milestones/M163.md`): the delete-all joins the
            // matrix with the other Act verbs.
            "storage.wipe",
            // M159 (`docs/milestones/M159.md`): the review queue joins the
            // matrix — the list/view reads and the batch decide action.
            "queue.list",
            "queue.view",
            "queue.decide",
        ] {
            assert!(
                required_capability(method).is_some(),
                "{method} must be in the matrix"
            );
        }
        for method in ["session.open", "session.ping", "session.close"] {
            assert!(
                required_capability(method).is_none(),
                "{method} is protocol-level"
            );
        }
    }

    /// M9 T3 (A2): the extension cannot reach user-action or read methods;
    /// its two sensing methods stay allowed. M17 T2: `metrics.get` is denied
    /// to the sensing role.
    #[test]
    fn extension_role_is_denied_actions_and_reads() {
        for method in [
            "repo.open",
            "repo.mute",
            "repo.set_root",
            "config.set",
            "tab.focus",
            "dashboard.get",
            "config.get",
            "dashboard.subscribe",
            "metrics.get",
            // M54 T3: the extension never fabricates agent states.
            "asp.report",
            // M96 slice 3: the settings document seam is operator-class —
            // the extension can neither export, import nor reset.
            "config.export",
            "config.import",
            "config.reset",
            // M97: the permissions center is an app surface — the
            // extension never reads the probe answer.
            "permissions.describe",
            // M98: the shortcuts pane is an app surface too — the
            // extension never reads the catalogue nor writes a binding.
            "shortcuts.describe",
            "shortcuts.set",
            // M116: the attention inbox is a cockpit surface — the
            // extension never lists the queue nor triages it.
            "inbox.list",
            "inbox.ack",
            "inbox.snooze",
            // M152: the session notes are the user's own data — the
            // extension (sensing only) never reads, writes or searches
            // them.
            "note.list",
            "note.search",
            "note.put",
            "note.delete",
            "note.export",
            "bookmark.put",
            "bookmark.delete",
            // M156: the storage view and the cleanup verbs are app/CLI
            // surfaces — the extension (sensing only) never reads the
            // usage, previews a plan nor applies one.
            "storage.usage",
            "storage.cleanup.preview",
            "storage.cleanup.apply",
            "storage.undo",
            "storage.export",
            // M159: the review queue is a cockpit surface — the extension
            // (sensing only) never lists the triage queue, reads a review
            // payload nor decides one.
            "queue.list",
            "queue.view",
            "queue.decide",
        ] {
            assert!(
                !role_allows(Some(ClientRole::Extension), method),
                "extension must be denied {method}"
            );
        }
        for method in ["tab.sync", "tab.notify_focused", "session.ping"] {
            assert!(
                role_allows(Some(ClientRole::Extension), method),
                "extension keeps {method}"
            );
        }
    }

    /// M9 T3: the REQ-012 plugin rule is preserved by the matrix.
    #[test]
    fn plugin_role_rule_is_preserved() {
        assert!(!role_allows(Some(ClientRole::Plugin), "repo.open"));
        assert!(role_allows(Some(ClientRole::Plugin), "dashboard.get"));
        // Handshake-less sessions are denied everything capability-gated.
        assert!(!role_allows(None, "tab.sync"));
        assert!(
            role_allows(None, "session.ping"),
            "protocol-level stays open"
        );
    }

    /// M9 T2: fail-closed admission answers the spec's `2001`.
    #[test]
    fn admission_is_fail_closed_with_e2001() {
        let euid = 4242;
        assert_eq!(decide_admission(Some(4242), euid), Admission::Allow);
        assert_eq!(decide_admission(Some(4243), euid), Admission::Refuse(2001));
        assert_eq!(decide_admission(None, euid), Admission::Refuse(2001));
    }
}
