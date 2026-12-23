//! Mechanical M1 A3 split: the config family's pure-read arms of
//! [`crate::actors::registry::RegistryMsg`] — `PlatformCatalogue`,
//! `NotifyPolicies`, `ConfigView` and M97's `PermissionsProbe` — moved
//! verbatim out of `actors/registry.rs::process_config_msg` so the
//! registry actor file honors the 600-line source budget
//! (`braid-model/tests/source_file_budget.rs`), the same convention
//! `daemon_audit.rs`'s handle-method split used. The public API is
//! unchanged: each arm takes the actor state and its reply channel, and
//! every arm stays a pure read over the actor-owned state (the M97
//! run-dir ledger/update-state work stays in the router's blocking task,
//! INV-01).

use crate::actors::registry::ConfigView;
use crate::commands::{editor_catalogue, notification_policies, platform_catalogue};
use crate::state::DaemonState;
use tokio::sync::oneshot;

/// M96 T2 slice 2: the registry catalogues the settings panes render
/// (agents, browsers, terminals) with the installed probe — a pure read
/// over the actor-owned state, like `ConfigView`.
pub(crate) fn platform_catalogue_arm(
    st: &DaemonState,
    reply: oneshot::Sender<braid_proto::v2::PlatformCatalogueResult>,
) {
    let _ = reply.send(platform_catalogue(st));
}

/// M97 (`docs/milestones/M97.md`): the permissions center's fresh probe
/// run — one tri-state answer per tracked kind (A1's live re-check; the
/// ledger/update-state file work stays in the router's blocking task,
/// INV-01). The run dir derives from the pinned socket path (the doctor
/// `fix.rs` convention).
pub(crate) fn permissions_probe_arm(
    st: &DaemonState,
    reply: oneshot::Sender<crate::permissions_describe::ProbeAnswer>,
) {
    let answer = crate::permissions_describe::permissions_probe(
        &*st.platform.permissions,
        &*st.platform.clock,
        &st.config.daemon.socket_path,
    );
    let _ = reply.send(answer);
}

/// M96 T2 slice 2: the M110 policy preview — the effective policy set
/// plus the pause gate, flattened for the pane. A pure read.
pub(crate) fn notify_policies_arm(
    st: &DaemonState,
    reply: oneshot::Sender<braid_proto::v2::NotificationPoliciesResult>,
) {
    let _ = reply.send(notification_policies(st));
}

/// The live config projection the settings panes' editable controls bind
/// to (the `config.get` shape over the actor-owned state).
pub(crate) fn config_view_arm(st: &DaemonState, reply: oneshot::Sender<ConfigView>) {
    let _ = reply.send(ConfigView {
        auto_download_zip: st.config.auto_download_zip,
        // M100 T3 (`docs/milestones/M100.md`): the Spotlight gate the
        // app's indexer binds to (INV-15: the daemon's honest state).
        spotlight_indexing: st.config.spotlight_indexing,
        favorite_editor: st.config.editor.favorite.clone(),
        notify_when_focused: st.config.notifications.notify_when_focused,
        paused: st.config.notifications.paused,
        min_working_ms: st.config.notifications.min_working_ms,
        protocol_v1_shim: st.config.daemon.protocol_v1_shim,
        editors: editor_catalogue(st),
        // M114 T1/A2: the sound pipeline's live values (the pane binds to
        // what the daemon runs — INV-15), echoed in the config-string form.
        sound_default: st.config.notifications.sound.default.choice_string(),
        sound_per_kind: st
            .config
            .notifications
            .sound
            .per_kind
            .iter()
            .map(|(kind, choice)| (kind.clone(), choice.choice_string()))
            .collect(),
        sound_rate_limit_ms: st.config.notifications.sound.rate_limit_ms,
    });
}
