//! The M114 sound pipeline (`docs/milestones/M114.md`): the daemon-side
//! resolution and rapid-repeat gate behind the stamped payload — T1's
//! per-kind selection (`system` / `silent` / named custom file) and T2's
//! "rate-limit rapid repeats".
//!
//! Resolution order (A2: "Sounds configurable per kind and per policy"):
//! the winning policy's `sound` override first, then
//! `[notifications.sound.per_kind]`, then the section default. A named
//! custom file stamps only when it exists under `~/Library/Sounds`
//! (INV-15: an unresolvable sound degrades to silence and logs, never to
//! the default). The gate is in-memory per (kind, repo): a second audible
//! sound inside `rate_limit_ms` stamps silent — the banner still posts,
//! only the repeat sound is suppressed.
//!
//! The resolution itself is pure; the file-existence check is the only
//! filesystem touch and runs where the payload is built (the delivery
//! tail's existing I/O profile, like the M66 discovery seam), never while
//! the registry actor holds its state lock (INV-01).

use braid_model::config_notify::{NotificationSoundConfig, SoundChoice};
use braid_platform::{
    AlertKind, NotificationPayload, NotificationSound, custom_sound_search_dirs, interruption_for,
    resolve_sound_choice,
};
use std::collections::BTreeMap;
/// The rapid-repeat state (T2): `(kind, repo) → last-played epoch-ms`.
/// Bounded by the same INV-13 sweep discipline as the M110 rate windows —
/// [`SoundRecent::prune`] runs in [`crate::state::DaemonState::prune_stale`].
/// `pub` because the state field it backs is (the M17/INV-13 soak surfaces
/// read the daemon state).
#[derive(Default)]
pub struct SoundRecent {
    last_played_ms: BTreeMap<(String, String), u64>,
}

impl SoundRecent {
    /// Whether `(kind, repo)` played inside the last `window_ms`.
    fn played_within(&self, kind: &str, repo: &str, now_ms: u64, window_ms: u64) -> bool {
        self.last_played_ms
            .get(&(kind.to_string(), repo.to_string()))
            .is_some_and(|&last| now_ms.saturating_sub(last) < window_ms)
    }

    /// Records an actual play (only audible sounds are recorded — a
    /// rate-limited or silent stamp never extends the window).
    pub(crate) fn record(&mut self, kind: &str, repo: &str, now_ms: u64) {
        self.last_played_ms
            .insert((kind.to_string(), repo.to_string()), now_ms);
    }

    /// Ages out entries past the retention window (INV-13 bounded state;
    /// the dedup retention is the same lifetime the M110 windows ride).
    pub(crate) fn prune(&mut self, now_ms: u64, retention_ms: u64) {
        self.last_played_ms
            .retain(|_, &mut last| now_ms.saturating_sub(last) < retention_ms);
    }
}

/// The configured choice for one alert kind with the per-policy override
/// applied (A2): `policy` wins when present, else the per-kind map, else
/// the section default. Pure — no filesystem, no state.
#[must_use]
pub(crate) fn configured_choice<'a>(
    sound: &'a NotificationSoundConfig,
    policy: Option<&'a SoundChoice>,
    kind: AlertKind,
) -> &'a SoundChoice {
    let kind_name = kind_name(kind);
    policy.unwrap_or(sound.choice_for(kind_name))
}

/// Resolves the payload sound for one alert: the configured choice mapped
/// through the filesystem (a named file stamps only when installed). The
/// `Passive` interruption is honored by the stamp
/// ([`interruption_for`] + `braid_platform::effective_sound`), not here —
/// the config's choice stays visible in the resolve logs.
#[must_use]
pub(crate) fn resolve_alert_sound(
    sound: &NotificationSoundConfig,
    policy: Option<&SoundChoice>,
    kind: AlertKind,
    sound_dirs: &[std::path::PathBuf],
) -> NotificationSound {
    let choice = configured_choice(sound, policy, kind);
    let resolved = resolve_sound_choice(choice, sound_dirs);
    if let (SoundChoice::Named(name), NotificationSound::Silent) = (choice, &resolved) {
        tracing::warn!(
            kind = %kind_name(kind),
            sound = %name,
            "custom notification sound not installed in ~/Library/Sounds; \
             the alert posts without sound (INV-15)"
        );
    }
    resolved
}

/// The rate-limit gate (T2): the resolved sound unless `(kind, repo)`
/// already played inside the window — a rapid repeat stamps silent.
#[must_use]
pub(crate) fn gate_alert_sound(
    st_sound: &NotificationSoundConfig,
    recent: &SoundRecent,
    policy: Option<&SoundChoice>,
    kind: AlertKind,
    repo: &str,
    now_ms: u64,
    sound_dirs: &[std::path::PathBuf],
) -> NotificationSound {
    let resolved = resolve_alert_sound(st_sound, policy, kind, sound_dirs);
    if resolved == NotificationSound::Silent {
        return resolved;
    }
    if recent.played_within(kind_name(kind), repo, now_ms, st_sound.rate_limit_ms) {
        return NotificationSound::Silent;
    }
    resolved
}

/// Records an audible play after the banner actually delivered (the
/// payload's stamped sound decided the audible question).
pub(crate) fn record_played(
    recent: &mut SoundRecent,
    payload: &NotificationPayload,
    repo: &str,
    now_ms: u64,
) {
    if payload.sound != NotificationSound::Silent {
        recent.record(kind_name(payload.kind), repo, now_ms);
    }
}

/// The `AlertKind` snake name (the per-kind map's key vocabulary).
#[must_use]
pub(crate) fn kind_name(kind: AlertKind) -> &'static str {
    kind.as_str()
}

/// Builds the preview payload the settings window's preview button hears
/// (T2): the requested kind, the localized preview copy, the kind's
/// interruption level (a preview of a `Passive` kind honestly posts
/// silent — it shows exactly what the alert will do) and the resolved
/// sound. The banner routes through the production notifier, so the user
/// hears the configured pipeline, not a local guess. State-independent by
/// design — the resolution (`resolve_alert_sound`) reads the config at the
/// call site, so the preview banner is not lifecycle-managed (M115: a
/// preview carries no stable identifier, nothing to withdraw).
pub(crate) fn preview_payload(kind: AlertKind) -> NotificationPayload {
    let locale = std::env::var("CONTEXT_BRAID_LOCALE")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "en".to_string());
    let kind_label = braid_platform::alert_kind_label(kind, &locale);
    let title = rust_i18n::t!("notif.sound.preview_title", locale = locale.as_str()).to_string();
    let body = rust_i18n::t!(
        "notif.sound.preview_body",
        locale = locale.as_str(),
        kind = kind_label
    )
    .to_string();
    NotificationPayload {
        repo_name: "ContextBraid".to_string(),
        browser: String::new(),
        window_id: 0,
        tab_id: 0,
        url: String::new(),
        kind,
        raw_title: String::new(),
        interruption: interruption_for(kind),
        // The preview copy is the final copy (stamped here once — the M112
        // convention) but it is the preview's own text, not the standard
        // alert render: `stamp_rendered_copy` would rebuild it from the
        // alert template and lose the preview wording.
        rendered: Some(braid_platform::RenderedCopy {
            title,
            subtitle: String::new(),
            body,
        }),
        ..NotificationPayload::default()
    }
}

/// The daemon's sound dirs: the user-owned alert-sound directory the
/// `UNNotificationSound` search path honors (`~/Library/Sounds`).
pub(crate) fn sound_dirs(home: &std::path::Path) -> Vec<std::path::PathBuf> {
    custom_sound_search_dirs(home)
}

#[cfg(test)]
mod tests {
    use super::*;
    use braid_model::config_notify::{NotificationSoundConfig, SoundChoice};
    use std::path::PathBuf;

    fn temp_sounds_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("braid-m114-daemon-{tag}-{}", std::process::id()));
        // error-lint: deliberate drop — the stale test dir is best-effort cleanup
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("sounds dir");
        dir
    }

    /// M114 A2: the winning policy's `sound` override outranks the
    /// per-kind section, which outranks the section default.
    #[test]
    fn resolution_order_is_policy_then_kind_then_default() {
        let mut sound = NotificationSoundConfig::default();
        sound
            .per_kind
            .insert("needs_attention".to_string(), SoundChoice::Silent);
        sound.default = SoundChoice::System;

        assert_eq!(
            resolve_alert_sound(&sound, None, AlertKind::NeedsAttention, &[]),
            NotificationSound::Silent,
            "the per-kind choice wins"
        );
        assert_eq!(
            resolve_alert_sound(&sound, None, AlertKind::TaskReview, &[]),
            NotificationSound::System,
            "no per-kind entry → the section default"
        );
        assert_eq!(
            resolve_alert_sound(
                &sound,
                Some(&SoundChoice::Named("Submarine.aiff".to_string())),
                AlertKind::NeedsAttention,
                &[],
            ),
            NotificationSound::Silent,
            "a named file that is not installed degrades to silence (INV-15)"
        );
    }

    /// M114 T1: a named custom sound stamps when the file exists in the
    /// search dirs.
    #[test]
    fn a_named_sound_resolves_when_installed() {
        let dir = temp_sounds_dir("named");
        // The search path is `<dir>/Library/Sounds` (the resolver mirrors
        // `custom_sound_search_dirs`), so the fixture installs there.
        let sounds = dir.join("Library").join("Sounds");
        std::fs::create_dir_all(&sounds).expect("sounds dir");
        std::fs::write(sounds.join("Submarine.aiff"), b"fake").expect("fixture");
        let mut sound = NotificationSoundConfig::default();
        sound.per_kind.insert(
            "needs_attention".to_string(),
            SoundChoice::Named("Submarine.aiff".into()),
        );
        assert_eq!(
            resolve_alert_sound(
                &sound,
                None,
                AlertKind::NeedsAttention,
                &[dir.join("Library").join("Sounds")]
            ),
            NotificationSound::Named("Submarine.aiff".to_string()),
            "the installed file stamps the named sound"
        );
        // error-lint: deliberate drop — teardown cleanup must not mask the assertions
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// M114 T2: "rate-limit rapid repeats" — the first audible sound
    /// passes, a repeat inside the window stamps silent, and after the
    /// window the sound returns. A silent stamp never extends the window.
    #[test]
    fn the_gate_silences_rapid_repeats() {
        let sound = NotificationSoundConfig::default();
        let mut recent = SoundRecent::default();
        let dirs: Vec<PathBuf> = Vec::new();
        let t0 = 1_797_157_800_000_u64;

        let first = gate_alert_sound(
            &sound,
            &recent,
            None,
            AlertKind::TaskReview,
            "demo",
            t0,
            &dirs,
        );
        assert_eq!(
            first,
            NotificationSound::System,
            "the first play is audible"
        );
        recent.record("task_review", "demo", t0);

        let repeat = gate_alert_sound(
            &sound,
            &recent,
            None,
            AlertKind::TaskReview,
            "demo",
            t0 + 500,
            &dirs,
        );
        assert_eq!(
            repeat,
            NotificationSound::Silent,
            "the rapid repeat is silenced (T2)"
        );

        let other_kind = gate_alert_sound(
            &sound,
            &recent,
            None,
            AlertKind::NeedsAttention,
            "demo",
            t0 + 500,
            &dirs,
        );
        assert_eq!(
            other_kind,
            NotificationSound::System,
            "a different kind is not rate-limited by the first"
        );
        let other_repo = gate_alert_sound(
            &sound,
            &recent,
            None,
            AlertKind::TaskReview,
            "other",
            t0 + 500,
            &dirs,
        );
        assert_eq!(
            other_repo,
            NotificationSound::System,
            "a different repo is not rate-limited by the first"
        );

        let after = gate_alert_sound(
            &sound,
            &recent,
            None,
            AlertKind::TaskReview,
            "demo",
            t0 + 1_001,
            &dirs,
        );
        assert_eq!(
            after,
            NotificationSound::System,
            "past the window the sound returns"
        );
    }

    /// M114 T2: only audible plays record — a `Silent` stamp (a silent
    /// choice, a missing file) never opens or extends the rate window.
    #[test]
    fn only_audible_plays_record() {
        let mut recent = SoundRecent::default();
        let mut payload = NotificationPayload {
            kind: AlertKind::TaskReview,
            repo_name: "demo".to_string(),
            ..NotificationPayload::default()
        };
        payload.sound = NotificationSound::Silent;
        record_played(&mut recent, &payload, "demo", 1_000);
        let sound = NotificationSoundConfig::default();
        let dirs: Vec<PathBuf> = Vec::new();
        assert_eq!(
            gate_alert_sound(
                &sound,
                &recent,
                None,
                AlertKind::TaskReview,
                "demo",
                1_100,
                &dirs
            ),
            NotificationSound::System,
            "a silent play never opens the window"
        );
    }

    /// The prune ages out stale entries (INV-13 bounded state).
    #[test]
    fn the_prune_ages_out_stale_entries() {
        let mut recent = SoundRecent::default();
        recent.record("task_review", "demo", 1_000);
        recent.prune(1_000 + 400_000, 60_000);
        assert!(
            !recent.played_within("task_review", "demo", 1_060_001, 60_000),
            "the aged-out entry no longer gates"
        );
    }

    /// The kind-name vocabulary is exactly the `per_kind` key set the config
    /// validates against (the drift guard rides the same names).
    #[test]
    fn kind_names_match_the_alert_kinds() {
        for kind in [
            AlertKind::NeedsAttention,
            AlertKind::ZipReady,
            AlertKind::TurnComplete,
            AlertKind::DropInboxZip,
            AlertKind::TaskReview,
            AlertKind::TaskFailed,
            AlertKind::CiFailed,
            AlertKind::CiSucceeded,
            AlertKind::PrUpdate,
        ] {
            assert!(
                braid_model::config_notify::ALERT_KIND_NAMES.contains(&kind_name(kind)),
                "{} missing from ALERT_KIND_NAMES",
                kind_name(kind)
            );
        }
    }
}
