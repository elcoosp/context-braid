//! The snooze vocabulary shared by the notification actions (M113 T2,
//! `docs/milestones/M113.md`) and the `repo.snooze` protocol method: one
//! enum, one wire shape, no mirror types.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The snooze presets the plan pins (M113 T2: "Snooze (10 min/1 h/
/// tomorrow)"). Lives in `braid-model` because both the notification
/// payload (`braid-platform`, where the actions are stamped) and the
/// protocol params (`braid-proto`, where `repo.snooze` is validated)
/// consume it — the notification button and the handler speak the same
/// vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnoozePreset {
    /// Silenced until ten minutes from now.
    TenMinutes,
    /// Silenced until one hour from now.
    OneHour,
    /// Silenced until the next calendar day's 09:00 local — the
    /// wake-morning rule (always the NEXT day, so a 03:00 stamp still
    /// lands past the coming morning).
    Tomorrow,
}
