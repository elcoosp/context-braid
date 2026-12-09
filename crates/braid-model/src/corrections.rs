//! The M70 corrections and local-learning layer (`docs/milestones/M70.md`).
//!
//! > **T1.** Add actions: "Pin this conversation to repo X", "This is not
//! > repo X", "Ignore this tab", persisted by `(platform, conversation_id)`
//! > rather than tab id so they survive restarts.
//! > **T2.** Learn per-user weights and per-repo aliases (e.g. product
//! > name vs repo name) with simple, inspectable logistic updates; show
//! > learned aliases in settings with delete.
//! > **T3.** Export/import of bindings and aliases; reset-learning button.
//!
//! The layer is pure data + policy: the daemon owns persistence (the
//! M12/M13 store) and feeds the layer into [`crate::match_v2`] as the
//! strongest signal (T1) and the alias channel (T2). Nothing here touches
//! the network — A3 ("no learned data leaves the device") holds by
//! construction; [`export_learning`] exists only for the user-initiated
//! settings export (T3).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The learning rate of the alias weight update (T2: "simple, inspectable
/// logistic updates"): `w ← w + rate × (target − w)` with `target ∈ {0, 1}`.
pub const ALIAS_LEARNING_RATE: f64 = 0.5;
/// Learned-alias weight floor: decayed aliases stay inspectable instead of
/// silently vanishing.
pub const ALIAS_WEIGHT_FLOOR: f64 = 0.05;
/// Learned-alias weight ceiling.
pub const ALIAS_WEIGHT_CEILING: f64 = 0.95;
/// The starting weight of a freshly observed alias.
pub const ALIAS_WEIGHT_START: f64 = 0.5;

/// The stable identity of one conversation: the reporting platform
/// (browser or agent id) plus the conversation id the reporter computed
/// (M39 SPA identity) — or its URL when the reporter predates the field.
/// Corrections key on this pair, so they survive tab-id reuse and restarts
/// (T1).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub struct ConversationKey {
    /// The reporting platform id (`chrome`, `brave`, an ASP agent name).
    pub platform: String,
    /// The conversation id or URL fallback.
    pub conversation_id: String,
}

impl ConversationKey {
    /// The correction key for one live tab payload (T1): the reporting
    /// platform plus the reporter-computed conversation id (M39) or its
    /// URL fallback (A1: the correction applies to the same conversation
    /// URL). The daemon and the engine share this mapping, so the key a
    /// client corrects is the key a later match consults.
    #[must_use]
    pub fn for_tab(platform: &str, conversation_id: Option<&str>, url: &str) -> Self {
        Self {
            platform: platform.to_string(),
            conversation_id: conversation_id
                .filter(|id| !id.is_empty())
                .map_or_else(|| url.to_string(), str::to_string),
        }
    }
}

/// One user correction action (T1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CorrectionAction {
    /// "Pin this conversation to repo X" — the strongest match signal.
    Pin {
        /// The repository the conversation belongs to.
        repo: String,
    },
    /// "This is not repo X" — the repo leaves this conversation's
    /// candidates.
    Never {
        /// The rejected repository.
        repo: String,
    },
    /// "Ignore this tab" — no matching, no grouping, no alerts.
    Ignore,
}

/// One persisted correction (T1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MatchCorrection {
    /// The conversation the correction applies to.
    pub key: ConversationKey,
    /// The action.
    pub action: CorrectionAction,
    /// When the user corrected it (epoch ms).
    pub updated_ms: u64,
}

/// The in-memory mirror of the persisted corrections (T1): keyed lookup
/// for the matching engine and the alert path.
#[derive(Debug, Clone, Default)]
pub struct CorrectionLayer {
    corrections: BTreeMap<ConversationKey, MatchCorrection>,
}

impl CorrectionLayer {
    /// An empty layer.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies (or replaces) one correction — the newest action wins per
    /// conversation (T1: unpin is `remove`, re-pin replaces).
    pub fn remember(&mut self, correction: MatchCorrection) {
        self.corrections.insert(correction.key.clone(), correction);
    }

    /// Drops one conversation's correction (the "unpin" action, T1).
    pub fn remove(&mut self, key: &ConversationKey) -> Option<MatchCorrection> {
        self.corrections.remove(key)
    }

    /// One correction lookup (the daemon consults the live evidence for a
    /// conversation, the settings list renders the row).
    #[must_use]
    pub fn get(&self, key: &ConversationKey) -> Option<&MatchCorrection> {
        self.corrections.get(key)
    }

    /// The pinned repo for a conversation, `None` when unpinned or
    /// corrected differently (the M69 `user_binding` slot feeds from here).
    #[must_use]
    pub fn binding_for(&self, key: &ConversationKey) -> Option<&str> {
        self.corrections
            .get(key)
            .and_then(|correction| match &correction.action {
                CorrectionAction::Pin { repo } => Some(repo.as_str()),
                CorrectionAction::Never { .. } | CorrectionAction::Ignore => None,
            })
    }

    /// Whether `repo` was rejected for this conversation ("This is not
    /// repo X", T1).
    #[must_use]
    pub fn excludes(&self, key: &ConversationKey, repo: &str) -> bool {
        self.corrections.get(key).is_some_and(|correction| {
            matches!(&correction.action, CorrectionAction::Never { repo: rejected } if rejected == repo)
        })
    }

    /// Whether the conversation is ignored entirely ("Ignore this tab", T1).
    #[must_use]
    pub fn is_ignored(&self, key: &ConversationKey) -> bool {
        self.corrections
            .get(key)
            .is_some_and(|correction| matches!(correction.action, CorrectionAction::Ignore))
    }

    /// Every correction, oldest key first (inspectable; the settings list).
    pub fn iter(&self) -> impl Iterator<Item = &MatchCorrection> {
        self.corrections.values()
    }

    /// The number of stored corrections.
    #[must_use]
    pub fn len(&self) -> usize {
        self.corrections.len()
    }

    /// Whether no corrections are stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.corrections.is_empty()
    }

    /// Drops every correction; returns how many (T3 reset-learning).
    pub fn clear(&mut self) -> usize {
        let removed = self.corrections.len();
        self.corrections.clear();
        removed
    }
}

/// One learned alias (T2): a token that keeps meaning `repo` for this
/// user — the product name vs repo name case — with an inspectable
/// logistic weight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AliasEntry {
    /// The learned token (e.g. the product name).
    pub alias: String,
    /// The repository it stands for.
    pub repo: String,
    /// The weight in `[floor, ceiling]`; higher means the user pinned
    /// conversations carrying this alias more consistently.
    pub weight: f64,
    /// When the weight last moved (epoch ms).
    pub updated_ms: u64,
}

/// The learned-alias table (T2), keyed by alias.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LearnedAliases {
    entries: BTreeMap<String, AliasEntry>,
}

impl LearnedAliases {
    /// An empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// One feedback step of the logistic update (T2): `w ← w + rate ×
    /// (target − w)`, clamped to the floor/ceiling. Positive feedback from
    /// a pin, negative from a "not repo X" — inspectable via
    /// [`LearnedAliases::entries`].
    pub fn apply_feedback(&mut self, alias: &str, repo: &str, positive: bool, updated_ms: u64) {
        let target = if positive { 1.0 } else { 0.0 };
        let entry = self.entries.entry(alias.to_string()).or_insert(AliasEntry {
            alias: alias.to_string(),
            repo: repo.to_string(),
            weight: ALIAS_WEIGHT_START,
            updated_ms,
        });
        if entry.repo != repo {
            // The alias now means a different repo: start from the middle.
            entry.repo = repo.to_string();
            entry.weight = ALIAS_WEIGHT_START;
        }
        entry.weight += ALIAS_LEARNING_RATE * (target - entry.weight);
        entry.weight = entry.weight.clamp(ALIAS_WEIGHT_FLOOR, ALIAS_WEIGHT_CEILING);
        entry.updated_ms = updated_ms;
    }

    /// Reads one alias entry.
    #[must_use]
    pub fn lookup(&self, alias: &str) -> Option<&AliasEntry> {
        self.entries.get(alias)
    }

    /// Every entry, alphabetically (the settings list, T2).
    pub fn entries(&self) -> impl Iterator<Item = &AliasEntry> {
        self.entries.values()
    }

    /// Writes one authoritative entry back (store rehydration): the
    /// persisted weight is the truth the logistic ladder approximates.
    pub fn insert(&mut self, entry: AliasEntry) {
        self.entries.insert(entry.alias.clone(), entry);
    }

    /// Deletes one alias (T2: "show learned aliases in settings with
    /// delete").
    pub fn remove(&mut self, alias: &str) -> Option<AliasEntry> {
        self.entries.remove(alias)
    }

    /// Drops every alias; returns how many (T3 reset-learning).
    pub fn clear(&mut self) -> usize {
        let removed = self.entries.len();
        self.entries.clear();
        removed
    }

    /// The number of learned aliases.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no aliases are learned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The user-initiated export document (T3): bindings and aliases in one
/// local JSON file. M71 T4 (`docs/milestones/M71.md`): the project groups
/// ride the same export (v2 documents; v1 imports degrade to an empty
/// directory). Imported state rehydrates through the same store methods —
/// no network type anywhere in the surface (A3).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LearningExport {
    /// Export format version (1 = M70 learning, 2 = learning + projects).
    pub version: u32,
    /// The corrections, newest updates included.
    pub corrections: Vec<MatchCorrection>,
    /// The learned aliases with their weights.
    pub aliases: Vec<AliasEntry>,
    /// The project groups (M71 T4); absent on v1 documents.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<crate::projects::ProjectGroup>,
}

/// Serializes the learning state for the settings export (T3), including
/// the project groups (M71 T4).
#[must_use]
pub fn export_learning(
    corrections: &CorrectionLayer,
    aliases: &LearnedAliases,
    projects: &crate::projects::ProjectDirectory,
) -> String {
    let export = LearningExport {
        version: 2,
        corrections: corrections.iter().cloned().collect(),
        aliases: aliases.entries().cloned().collect(),
        projects: projects.iter().cloned().collect(),
    };
    serde_json::to_string_pretty(&export).unwrap_or_else(|_| "{}".to_string())
}

/// Parses a learning export back into both tables (T3 import). Unknown
/// fields are ignored, so newer exports degrade gracefully; v1 documents
/// import with an empty project directory (M71 T4).
///
/// # Errors
///
/// Returns an error when the document is not a valid learning export.
pub fn import_learning(
    json: &str,
) -> Result<
    (
        CorrectionLayer,
        LearnedAliases,
        crate::projects::ProjectDirectory,
    ),
    serde_json::Error,
> {
    let export: LearningExport = serde_json::from_str(json)?;
    let mut corrections = CorrectionLayer::new();
    for correction in export.corrections {
        corrections.remember(correction);
    }
    let mut aliases = LearnedAliases::new();
    for entry in export.aliases {
        aliases.entries.insert(entry.alias.clone(), entry);
    }
    let mut projects = crate::projects::ProjectDirectory::new();
    for group in export.projects {
        // Invalid groups (older export formats) degrade to a skip, never a
        // failed import.
        let _ = projects.upsert(group);
    }
    Ok((corrections, aliases, projects))
}

/// The M70 alias channel for the M69 engine: an alias hit contributes its
/// learned weight scaled by this base — a half-trusted alias (0.5) stays
/// well under the bind threshold, a consistently confirmed one (≈0.94)
/// carries a title-only bind.
pub const ALIAS_SIGNAL_BASE: f64 = 0.70;
