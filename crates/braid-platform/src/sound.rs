//! The M114 sound vocabulary and resolution helpers
//! (`docs/milestones/M114.md`): one sound decision per notification, made
//! by the daemon and stamped on the payload ("many front-ends, one brain"
//! — the M112 interruption/M113 actions pattern extended to sound).
//!
//! The pipeline: the config chooses per kind (the [`SoundChoice`] string
//! forms — `system`, `silent` or a sound file name; the config-side types
//! and the name-shape validator live in `braid_model::config_notify`), the
//! daemon resolves it to the payload's [`NotificationSound`], and every
//! transport maps the stamped value onto the platform sound resource. A
//! `Passive` interruption is system-suppressed, so it never sounds (A1:
//! "none when the system suppresses the notification"), and a named custom
//! file only stamps when the file actually exists on disk (INV-15 honest
//! degrade).

use braid_model::config_notify::{SoundChoice, valid_custom_sound_name};
use std::path::{Path, PathBuf};

/// Re-exported so the settings-UI and doctor consumers find the sound
/// vocabulary next to the resolver that consumes it. `NotificationSound`
/// lives model-side (the wire types carry it; the dependency direction is
/// model ← proto ← platform) — the platform keeps the resolution logic.
pub use braid_model::config_notify::{ALERT_KIND_NAMES, NotificationSound, SOUND_FILE_EXTENSIONS};

/// The sound that must actually play for a stamped choice (M114 A1:
/// "Exactly one sound per notification; none when the system suppresses the
/// notification"): a `Passive` interruption lands in the notification
/// history without sound, so the choice never plays there.
#[must_use]
pub fn effective_sound(
    sound: &NotificationSound,
    interruption: crate::notify::InterruptionLevel,
) -> NotificationSound {
    if interruption == crate::notify::InterruptionLevel::Passive {
        NotificationSound::Silent
    } else {
        sound.clone()
    }
}

/// Resolves one configured [`SoundChoice`] against the custom-sound search
/// directories: `System`/`Silent` map 1:1; a named file stamps only when it
/// actually exists — a missing file degrades to silence instead of
/// promising a sound the system cannot play (INV-15). The caller logs the
/// degrade with the kind context.
#[must_use]
pub fn resolve_sound_choice(choice: &SoundChoice, dirs: &[PathBuf]) -> NotificationSound {
    match choice {
        SoundChoice::System => NotificationSound::System,
        SoundChoice::Silent => NotificationSound::Silent,
        SoundChoice::Named(name) => {
            debug_assert!(
                valid_custom_sound_name(name).is_ok(),
                "config-validated name"
            );
            if resolve_custom_sound(name, dirs).is_some() {
                NotificationSound::Named(name.clone())
            } else {
                NotificationSound::Silent
            }
        }
    }
}

/// The directories a named custom sound resolves against (M114 T1:
/// `UNNotificationSound` searches the app bundle and `~/Library/Sounds`;
/// the daemon can only verify the user-owned one).
#[must_use]
pub fn custom_sound_search_dirs(home: &Path) -> Vec<PathBuf> {
    vec![home.join("Library").join("Sounds")]
}

/// Resolves a named custom sound to an existing file (M114 T1: "optional
/// custom sound files"). `None` when no search directory holds the file —
/// the caller stamps [`NotificationSound::Silent`] and logs instead of
/// promising a sound the system cannot play (INV-15).
#[must_use]
pub fn resolve_custom_sound(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter()
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::InterruptionLevel;

    /// M114 A1: a `Passive` notification is system-suppressed — the
    /// effective sound is silent no matter what the config chose.
    #[test]
    fn effective_sound_is_silent_for_passive_interruptions() {
        for sound in [
            NotificationSound::System,
            NotificationSound::Silent,
            NotificationSound::Named("Submarine.aiff".to_string()),
        ] {
            assert_eq!(
                effective_sound(&sound, InterruptionLevel::Passive),
                NotificationSound::Silent,
                "a passive notification never sounds (A1)"
            );
        }
        assert_eq!(
            effective_sound(&NotificationSound::System, InterruptionLevel::Active),
            NotificationSound::System,
            "active keeps the stamped choice"
        );
        assert_eq!(
            effective_sound(
                &NotificationSound::Named("Funk.aiff".to_string()),
                InterruptionLevel::TimeSensitive
            ),
            NotificationSound::Named("Funk.aiff".to_string()),
            "time-sensitive keeps the stamped choice"
        );
    }

    /// M114 T1: the payload sound round-trips through the payload JSON the
    /// app channel and the one-shot helper share — the serde default keeps
    /// pre-M114 payloads playing the system sound.
    #[test]
    fn payload_sound_round_trips_with_serde_default() {
        #[derive(serde::Serialize, serde::Deserialize)]
        struct Holder {
            #[serde(default)]
            pub sound: NotificationSound,
        }
        let without: Holder = serde_json::from_str("{}").expect("a pre-M114 payload parses");
        assert_eq!(without.sound, NotificationSound::System);
        let named: Holder =
            serde_json::from_str(r#"{"sound":{"named":"Submarine.aiff"}}"#).expect("parses");
        assert_eq!(
            named.sound,
            NotificationSound::Named("Submarine.aiff".to_string())
        );
        let silent: Holder = serde_json::from_str(r#"{"sound":"silent"}"#).expect("parses");
        assert_eq!(silent.sound, NotificationSound::Silent);
        let encoded = serde_json::to_string(&NotificationSound::Named("Funk.aiff".to_string()))
            .expect("encodes");
        assert_eq!(encoded, r#"{"named":"Funk.aiff"}"#);
    }

    /// M114 T1: a named sound resolves only when the file actually exists
    /// in a search directory — a missing file degrades to silence honestly
    /// (INV-15).
    #[test]
    fn custom_sound_resolves_only_existing_files() {
        let dir = std::env::temp_dir().join(format!("braid-m114-sound-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp sounds dir");
        std::fs::write(dir.join("Submarine.aiff"), b"fake").expect("fixture");
        let dirs = vec![dir.clone()];
        assert_eq!(
            resolve_custom_sound("Submarine.aiff", &dirs),
            Some(dir.join("Submarine.aiff"))
        );
        assert_eq!(resolve_custom_sound("Missing.aiff", &dirs), None);
        let empty_dirs: Vec<PathBuf> = Vec::new();
        assert_eq!(resolve_custom_sound("Submarine.aiff", &empty_dirs), None);
        // error-lint: deliberate drop — teardown cleanup must not mask the assertions
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// M114 T1: the config choice maps onto the payload sound — `system`
    /// and `silent` 1:1, a named file only when it exists, a missing file
    /// to silence.
    #[test]
    fn sound_choices_resolve_against_the_filesystem() {
        let dir = std::env::temp_dir().join(format!("braid-m114-choice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp sounds dir");
        std::fs::write(dir.join("Funk.aiff"), b"fake").expect("fixture");
        let dirs = vec![dir.clone()];
        assert_eq!(
            resolve_sound_choice(&SoundChoice::System, &dirs),
            NotificationSound::System
        );
        assert_eq!(
            resolve_sound_choice(&SoundChoice::Silent, &dirs),
            NotificationSound::Silent
        );
        assert_eq!(
            resolve_sound_choice(&SoundChoice::Named("Funk.aiff".to_string()), &dirs),
            NotificationSound::Named("Funk.aiff".to_string()),
            "an existing file stamps the named sound"
        );
        assert_eq!(
            resolve_sound_choice(&SoundChoice::Named("Missing.aiff".to_string()), &dirs),
            NotificationSound::Silent,
            "a missing file degrades to silence (INV-15)"
        );
        // error-lint: deliberate drop — teardown cleanup must not mask the assertions
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The search dirs follow the macOS alert-sound convention.
    #[test]
    fn search_dirs_are_the_library_sounds_dir() {
        let dirs = custom_sound_search_dirs(Path::new("/Users/z"));
        assert_eq!(dirs, vec![PathBuf::from("/Users/z/Library/Sounds")]);
    }

    /// Drift guard: the model's `per_kind` key list is exactly the platform
    /// `AlertKind` vocabulary — a new kind must extend both, or the config
    /// validation and the daemon resolution drift apart.
    #[test]
    fn per_kind_keys_match_the_alert_kind_vocabulary() {
        let kinds = [
            crate::notify::AlertKind::NeedsAttention,
            crate::notify::AlertKind::ZipReady,
            crate::notify::AlertKind::TurnComplete,
            crate::notify::AlertKind::DropInboxZip,
            crate::notify::AlertKind::TaskReview,
            crate::notify::AlertKind::TaskFailed,
            crate::notify::AlertKind::CiFailed,
            crate::notify::AlertKind::CiSucceeded,
            crate::notify::AlertKind::PrUpdate,
        ];
        for kind in kinds {
            let quoted = serde_json::to_string(&kind).expect("the serde name");
            let name = quoted.trim_matches('"');
            assert!(
                ALERT_KIND_NAMES.contains(&name),
                "AlertKind {name} missing from ALERT_KIND_NAMES"
            );
        }
        assert_eq!(
            kinds.len(),
            ALERT_KIND_NAMES.len(),
            "same arity — extend both lists together"
        );
    }
}
