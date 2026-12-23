//! The M184 registry arm (`docs/milestones/M184.md`): the `shell.report`
//! message processing — the prompt-hook report folds through the
//! daemon-owned [`CommandTracker`](crate::shell::CommandTracker) and the
//! A2 notification rides the platform notifier seam (the same
//! delivery tail the M75/M81 alerts use). Mechanical M1 A3 split: one
//! theme per file, like `registry_projects.rs`.

use crate::actors::registry::RegistryMsg;
use crate::state::DaemonState;
use braid_model::shell::CommandNotification;
use tokio::sync::mpsc;

/// Routes the M184 `ShellReport` message (the registry dispatch's arm).
/// INV-01-safe: the fold is a sync, side-effect-light computation on the
/// actor; the notification goes through the platform notifier like every
/// other alert.
pub fn process_shell_msg(
    st: &mut DaemonState,
    msg: RegistryMsg,
    _effects: &mpsc::Sender<crate::actors::effects::Effect>,
) {
    let RegistryMsg::ShellReport { params, reply } = msg else {
        return;
    };
    if !params.fields_bounded() {
        let _ = reply.send(Err(
            "E3004: shell.report params exceed the field budgets".into()
        ));
        return;
    }
    let report = braid_model::shell::PromptReport {
        cwd: params.cwd,
        branch: params.branch,
        command_duration_ms: params.duration_ms,
        exit_status: if params.phase == "precmd" {
            Some(params.exit_status)
        } else {
            None
        },
        terminal_focused: params.terminal_focused,
    };
    if params.phase == "preexec" {
        st.shell_tracker.on_preexec(&report);
        let _ = reply.send(Ok(braid_proto::v2::ShellReportResult { notified: false }));
        return;
    }
    let notification = st.shell_tracker.on_precmd(&report);
    let mut delivered = false;
    if let Some(notification) = notification.as_ref() {
        delivered = raise_command_notification(st, notification);
    }
    let _ = reply.send(Ok(braid_proto::v2::ShellReportResult {
        notified: delivered,
    }));
}

/// Raises the A2 notification on the platform notifier (one per long
/// command completed in an unfocused terminal; the copy carries the exit
/// status and the duration, INV-08: no arguments anywhere), gated through
/// the M110 policy engine. Answers whether the banner actually delivered
/// so the `notified` reply stays honest.
fn raise_command_notification(st: &mut DaemonState, notification: &CommandNotification) -> bool {
    let repo_label = if notification.branch.is_empty() {
        std::path::Path::new(&notification.cwd)
            .file_name()
            .map_or_else(
                || notification.cwd.clone(),
                |name| name.to_string_lossy().into_owned(),
            )
    } else {
        notification.branch.clone()
    };
    let now = st.platform.clock.now_millis();
    let out = crate::notify_policy::decide(
        st,
        crate::notify_policy::NotifyRequest {
            kind: braid_model::notify_policy::NotificationKind::NeedsAttention,
            repo: &repo_label,
            platform_id: "terminal",
            session_id: "",
            focused_visible: false,
            occluded: false,
            active: None,
        },
        now,
    );
    let banner_allowed = matches!(
        &out,
        braid_model::notify_policy::Decision::Notify { actions, .. }
            if actions.contains(&braid_model::notify_policy::PolicyAction::Banner)
    );
    if !banner_allowed {
        tracing::debug!(
            site = "shell_command",
            reason = %crate::notify_policy::reason_of(&out),
            "shell long-command alert held by the notification policy"
        );
        return false;
    }
    st.notify_recent.record(
        &repo_label,
        braid_model::notify_policy::NotificationKind::NeedsAttention,
        now,
    );
    st.platform
        .notifier
        .notify(&braid_platform::NotificationPayload {
            repo_name: repo_label,
            browser: "terminal".to_string(),
            window_id: 0,
            tab_id: 0,
            url: String::new(),
            kind: braid_platform::AlertKind::NeedsAttention,
            raw_title: format!(
                "Long command finished in {} — {} s (exit {})",
                notification.cwd,
                notification.duration_ms / 1000,
                notification.exit_status
            ),
            ..braid_platform::NotificationPayload::default()
        });
    true
}
