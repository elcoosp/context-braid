//! M117 demo (`docs/milestones/M117.md`): the Focus-mode policy preset
//! end to end over the daemon state — the filter intent's apply engages
//! the mapped preset (A1), the effective set switches instantly at the
//! one computation point every decision path shares, an unmapped mode is
//! the honest no-op (A2), a broken map is the coded `E3003`, and the exit
//! restores the base set byte-for-byte.

use braid_daemon::focus_mode;
use braid_model::config_notify::{FocusConfig, FocusPreset};
use braid_model::notify_policy::{NotificationKind, NotificationPolicy};
use braid_platform::FakePlatform;
use tokio::sync::broadcast;

fn main() -> anyhow::Result<()> {
    let fake = std::sync::Arc::new(FakePlatform::new());
    let (tx, _) = broadcast::channel(8);
    let mut st = braid_daemon::state::DaemonState::new(
        braid_model::BraidConfig::default(),
        tx,
        fake.handles(),
    );

    // The production shape: two explicit M110 policies, one preset that
    // mutes the chatter and re-arms the deep-work policy, one mapped mode.
    st.config.notifications.policies = vec![
        NotificationPolicy {
            id: "deep-work".to_string(),
            scope: braid_model::notify_policy::PolicyScope::Global,
            kinds: None,
            conditions: braid_model::notify_policy::PolicyConditions::default(),
            actions: vec![braid_model::notify_policy::PolicyAction::Banner],
            digest: None,
            rate_limit: None,
            escalation: None,
            enabled: false,
            sound: None,
        },
        NotificationPolicy {
            id: "pr-update".to_string(),
            scope: braid_model::notify_policy::PolicyScope::Global,
            kinds: Some(vec![NotificationKind::Pr]),
            conditions: braid_model::notify_policy::PolicyConditions::default(),
            actions: vec![braid_model::notify_policy::PolicyAction::Banner],
            digest: None,
            rate_limit: None,
            escalation: None,
            enabled: true,
            sound: None,
        },
    ];
    st.config.notifications.focus = FocusConfig {
        map: [("work".to_string(), "deep_work".to_string())]
            .into_iter()
            .collect(),
        presets: [(
            "deep_work".to_string(),
            FocusPreset {
                paused: false,
                enable: vec!["deep-work".to_string()],
                disable: vec!["pr-update".to_string()],
            },
        )]
        .into_iter()
        .collect(),
    };

    // The base set: deep-work disabled, pr-update delivering.
    println!(
        "base      -> {} enabled of {}",
        st.config
            .notifications
            .effective_policies()
            .iter()
            .filter(|policy| policy.enabled)
            .count(),
        st.config.notifications.policies.len()
    );

    // A1 apply: the intent performs `notifications.focus` — one actor
    // message, no reload wait; the switched set is what the very next
    // delivery decision sees.
    let applied = focus_mode::apply(&mut st, "work", true)?;
    println!(
        "apply     -> preset {:?}, quiet {}, enabled {}",
        applied.preset, applied.quiet, applied.enabled_policies
    );
    let switched = st.config.notifications.effective_policies();
    println!(
        "switched  -> deep-work enabled: {}; pr-update enabled: {}",
        switched
            .iter()
            .any(|policy| policy.id == "deep-work" && policy.enabled),
        switched
            .iter()
            .any(|policy| policy.id == "pr-update" && policy.enabled)
    );

    // A2: an unmapped mode is the honest no-op, never a fabricated state.
    let unmapped = focus_mode::apply(&mut st, "gaming", true)?;
    println!(
        "unmapped  -> preset {:?}, active {}",
        unmapped.preset, unmapped.active
    );

    // A2: a broken map (a mode naming a preset that is not defined) is
    // the coded `E3003`, and no overlay is left behind.
    st.config
        .notifications
        .focus
        .map
        .insert("ghost".to_string(), "no_such_preset".to_string());
    match focus_mode::apply(&mut st, "ghost", true) {
        Err(err) => println!("broken    -> {err:#}"),
        Ok(result) => println!("broken    -> unexpectedly applied: {result:?}"),
    }

    // A1 revert: the exit clears the overlay; the base set stands again.
    let reverted = focus_mode::apply(&mut st, "work", false)?;
    println!(
        "revert    -> active {}, quiet {}, enabled {}",
        reverted.active, reverted.quiet, reverted.enabled_policies
    );
    Ok(())
}
