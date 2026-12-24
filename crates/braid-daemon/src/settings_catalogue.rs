//! The M96 T2 slice-2 settings-catalogue reads (`docs/milestones/M96.md`):
//! `platforms.catalogue` (the M35 single platform registry the Agents &
//! Sites, Browsers and Editors & Terminals panes render) and
//! `notifications.policies` (the M110 policy preview the Notifications
//! pane renders). Pure reads over the registry actor's state, split out
//! of `commands.rs` by the M1 A3 source-file budget; the public paths
//! re-export through `commands`.

use crate::state::DaemonState;

/// The M96 T2 slice-2 catalogue read (`platforms.catalogue`): the M35
/// single platform registry served over the protocol — agent platforms,
/// browsers and the terminal catalogue — each row probed for installation
/// exactly like the editor catalogue (M59 T2: bundle ids through the
/// `LaunchServices` probe, CLI names through the search-path probe). The
/// probe is a fast capability query, not blocking I/O; the per-site
/// consent states stay extension-side (M45), so none are served here
/// (INV-15: the pane states that honestly instead of guessing).
#[must_use]
pub fn platform_catalogue(st: &DaemonState) -> braid_proto::v2::PlatformCatalogueResult {
    let probe = st.platform.apps.as_ref();
    let agents = braid_platform::platform_registry::PLATFORMS
        .iter()
        .map(|entry| braid_proto::v2::AgentCatalogEntry {
            id: entry.id.to_string(),
            label: entry.display_name.to_string(),
            adapter: entry.adapter.map(str::to_string),
            raycast_only: entry.raycast_only,
        })
        .collect();
    let browsers = braid_platform::platform_registry::BROWSERS
        .iter()
        .map(|entry| {
            let installed = entry
                .bundle_id
                .is_some_and(|bundle| !probe.installed_apps(&[bundle]).is_empty());
            braid_proto::v2::BrowserCatalogEntry {
                id: entry.id.to_string(),
                label: entry.display_name.to_string(),
                installed,
            }
        })
        .collect();
    let terminals = braid_platform::platform_registry::TERMINALS
        .iter()
        .map(|entry| {
            let installed = match entry.bundle_id {
                Some(bundle) => !probe.installed_apps(&[bundle]).is_empty(),
                None => !probe.executables_on_path(entry.exe_names).is_empty(),
            };
            braid_proto::v2::TerminalCatalogEntry {
                id: entry.id.to_string(),
                label: entry.display_name.to_string(),
                kind: entry.kind.to_string(),
                focus_driver: entry.focus_driver.map(str::to_string),
                installed,
            }
        })
        .collect();
    braid_proto::v2::PlatformCatalogueResult {
        agents,
        browsers,
        terminals,
    }
}

/// The wire name of a serde enum value (the `snake_case` vocabulary the
/// schema pins) — the preview rows carry the same strings the wire type
/// would, so the pane labels cannot drift from the schema.
fn wire_name<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// The M96 T2 slice-2 notifications preview read (`notifications.policies`):
/// the effective policy set (`NotificationsConfig::effective_policies()` —
/// the exact rows the delivery paths evaluate, M91 T4's pause gate included)
/// flattened into pane rows. The daemon maps its own policy types, the pane
/// never re-derives (INV-15).
#[must_use]
pub fn notification_policies(st: &DaemonState) -> braid_proto::v2::NotificationPoliciesResult {
    let config = &st.config.notifications;
    let policies = config
        .effective_policies()
        .into_iter()
        .map(|policy| braid_proto::v2::PolicyPreviewEntry {
            id: policy.id,
            scope: match policy.scope {
                braid_model::notify_policy::PolicyScope::Global => "global".to_string(),
                braid_model::notify_policy::PolicyScope::Project(name) => {
                    format!("project:{name}")
                }
                braid_model::notify_policy::PolicyScope::Repo(label) => format!("repo:{label}"),
                braid_model::notify_policy::PolicyScope::Platform(id) => format!("platform:{id}"),
                braid_model::notify_policy::PolicyScope::Session(id) => format!("session:{id}"),
            },
            kinds: policy
                .kinds
                .unwrap_or_default()
                .iter()
                .map(wire_name)
                .collect(),
            actions: policy.actions.iter().map(wire_name).collect(),
            focused_hold: policy.conditions.focused == Some(false),
            enabled: policy.enabled,
            digest: policy.digest.is_some(),
            rate_limited: policy.rate_limit.is_some(),
            escalates: policy.escalation.is_some(),
        })
        .collect();
    braid_proto::v2::NotificationPoliciesResult {
        paused: config.paused,
        policies,
        // M117 A1 (additive): the live Focus overlay the pane reports —
        // `None` when no Focus mode is engaged (INV-15: the honest state).
        active_focus: config
            .active_focus
            .as_ref()
            .map(|active| braid_proto::v2::FocusStateView {
                mode: active.mode.clone(),
                preset: active.preset.clone(),
            }),
    }
}
