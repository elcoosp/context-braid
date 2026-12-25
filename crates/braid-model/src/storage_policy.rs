//! The M156 retention/cleanup decision core (`docs/milestones/M156.md`):
//! "Keep disk use predictable and visible with policies and one-click
//! cleanup." The planner folds the storage view's facts (sizes, ages,
//! policies) into a [`CleanupPlan`] — the single decision the janitor's
//! background pass, the `storage.cleanup.*` wire methods and the
//! `braid storage` verb all execute through their real edges.
//!
//! ## A1 (`docs/milestones/M156.md`)
//!
//! "Janitor never deletes artifacts referenced by active sessions or
//! unapplied items without consent." The planner encodes the gate
//! directly: an artifact referenced by an active session, or one whose
//! lifecycle has not reached `applied`/`discarded`, is only ever planned
//! as a [`CleanupItem`] with [`CleanupItem::consent_required`] set — the
//! executor refuses to run such an item without the user's explicit
//! consent flag (the wire re-checks, fail-closed).
//!
//! ## INV-12
//!
//! "Reversible by default. Any operation that changes a user's repository
//! or settings is previewable, confirmable, and undoable (or clearly
//! flagged as irreversible)." Artifact and orphan-blob items stage into
//! the undo window's trash (`reversible: true`); log-roll and chart-cache
//! items are regenerable data, not user content, and are flagged
//! irreversible instead. Worktrees and the database are report-only —
//! their cleanup verbs live with their owning milestones (M68/M82 and
//! M12 T4) and keep their own guardrails.
//!
//! The core is sans-IO (the M24 discipline): it reads a [`UsageSnapshot`]
//! and answers a plan; every scan and every delete happens in the edges
//! (`braid-store`'s executor, the daemon's janitor worker).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The storage-view categories (T1: "artifacts, worktrees, logs, caches,
/// DB"). The `snake_case` names are the stable wire vocabulary the Swift
/// pane renders verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StorageCategory {
    /// The artifact CAS + metadata rows (M131).
    Artifacts,
    /// The M68 worktrees (report-only: removal is the M82 verb).
    Worktrees,
    /// The M15 log directory (capped by `[logs].max_total_mb`).
    Logs,
    /// The M109 chart cache (LRU-capped, per-repo stems, H-032).
    Caches,
    /// The M12 SQLite store (reclaimed by `braid db vacuum`).
    Database,
}

impl StorageCategory {
    /// The stable wire name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Artifacts => "artifacts",
            Self::Worktrees => "worktrees",
            Self::Logs => "logs",
            Self::Caches => "caches",
            Self::Database => "database",
        }
    }

    /// Parses the wire name; `None` for an unknown name (INV-15: the pane
    /// renders unknown categories as raw JSON, never a guessed row).
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "artifacts" => Self::Artifacts,
            "worktrees" => Self::Worktrees,
            "logs" => Self::Logs,
            "caches" => Self::Caches,
            "database" => Self::Database,
            _ => return None,
        })
    }
}

/// One artifact's facts the planner decides on (the scan's projection of
/// the M131 row + the M72 session liveness probe).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactFact {
    /// The stable artifact id.
    pub id: String,
    /// The capture name (the plan's human-readable label).
    pub name: String,
    /// The content hash (the CAS blob name).
    pub sha256: String,
    /// The blob size in bytes.
    pub size: u64,
    /// Age relative to the snapshot's `now_ms` (`now - created`).
    pub age_ms: u64,
    /// The lifecycle state (`received|inspected|applied|discarded`).
    pub state: String,
    /// Whether the artifact's source session is still live (M72: not
    /// archived and inside the activity window). A1's first gate.
    pub referenced_by_active_session: bool,
}

/// One orphaned CAS blob (a leak: no metadata row references it — the
/// M131 A3 no-orphan property found one). Cleaning a leak needs no
/// consent: nothing can trace it to a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrphanBlob {
    /// The blob hash.
    pub sha256: String,
    /// The blob size in bytes.
    pub size: u64,
    /// Age relative to the snapshot's `now_ms`.
    pub age_ms: u64,
}

/// One category's usage line (T1: "sizes, ages, and policies").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CategoryUsage {
    /// The category.
    pub category: StorageCategory,
    /// Total bytes on disk.
    pub bytes: u64,
    /// The item count (blobs, rolls, charts, worktrees; `1` for the DB
    /// file).
    pub items: usize,
    /// The oldest item's age, when the category has dated items.
    pub oldest_age_ms: Option<u64>,
    /// The newest item's age, when the category has dated items.
    pub newest_age_ms: Option<u64>,
}

/// The facts one planner run decides on: the per-category usage lines,
/// the artifact facts and the orphaned blobs. Produced by the daemon's
/// scan (real fs/SQLite/git inputs) and by tests (M24 determinism).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UsageSnapshot {
    /// The scan's `now` (epoch ms) — ages are relative to it.
    pub now_ms: u64,
    /// The per-category usage lines (worktrees and the database included).
    pub categories: Vec<CategoryUsage>,
    /// The artifact facts (the bounded page the scan walked).
    pub artifacts: Vec<ArtifactFact>,
    /// The orphaned CAS blobs the scan found.
    pub orphan_blobs: Vec<OrphanBlob>,
}

/// Why an item is planned (the pane renders the reason; the executor
/// dispatches on it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CleanupReason {
    /// Past the artifact retention horizon (`keep N days`).
    RetentionAge {
        /// The policy horizon in whole days.
        keep_days: u32,
    },
    /// The quota policy (`keep N GB`): reclaiming this item brings the
    /// store back under the cap.
    Quota {
        /// The configured cap in bytes.
        max_bytes: u64,
    },
    /// The blob has no metadata row (a leak; M131 A3 repair).
    OrphanedBlob,
    /// The log directory is over `[logs].max_total_mb` — the oldest rolls
    /// go first (the M15 cap convention).
    LogCap {
        /// The configured cap in bytes.
        max_bytes: u64,
    },
    /// The chart cache is over the M109 cap — the LRU eviction runs.
    CacheEviction {
        /// The configured cap in bytes.
        max_bytes: u64,
    },
}

/// One planned cleanup action (T1: "safe cleanup with preview and undo
/// window" — the preview is a list of these).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CleanupItem {
    /// The category the item belongs to.
    pub category: StorageCategory,
    /// The target: the artifact id, the orphan hash, or the category-wide
    /// eviction label for the bulk log/cache items.
    pub target: String,
    /// The human-readable capture name (empty for bulk items).
    pub name: String,
    /// The bytes this item reclaims.
    pub bytes: u64,
    /// Why the item is planned.
    pub reason: CleanupReason,
    /// A1: the item touches an artifact referenced by an active session or
    /// an unapplied one — the executor refuses it without the user's
    /// explicit consent.
    pub consent_required: bool,
    /// INV-12: the item stages into the undo window's trash and can be
    /// restored; `false` means the operation is irreversible and flagged
    /// as such (regenerable logs/caches — never user content).
    pub reversible: bool,
}

/// The plan the executor runs (the wire's `storage.cleanup.preview`
/// answer and the janitor's per-pass decision).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CleanupPlan {
    /// The planned items, oldest candidate first.
    pub items: Vec<CleanupItem>,
    /// The bytes the executor reclaims without any consent (A1's safe set).
    pub reclaimable_bytes: u64,
    /// The bytes the consent-gated items would reclaim.
    pub consent_required_bytes: u64,
}

/// The cleanup policies the planner folds (T1: "keep N days / N GB /
/// applied-only"). The janitor's cadence and the undo window are
/// operations, not decisions — they live in the `[storage]` config
/// section, not here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StoragePolicy {
    /// Auto-clean applied artifacts older than this many days; `0` keeps
    /// everything by age.
    pub artifacts_keep_days: u32,
    /// The artifact-store quota in bytes; `0` = unlimited.
    pub artifacts_max_total_bytes: u64,
    /// Only settled artifacts (`applied`/`discarded`) join the plan when
    /// `true` (the default — the safest reading of "applied-only"); when
    /// `false`, unapplied artifacts join as consent-gated items. A1's
    /// consent gate is independent of this flag either way.
    pub artifacts_applied_only: bool,
    /// The log-directory cap in bytes (echoed from `[logs].max_total_mb`);
    /// `0` = the logs category is not janitor-managed.
    pub logs_max_total_bytes: u64,
    /// The chart-cache cap in bytes (the M109 cache cap); `0` = the cache
    /// category is not janitor-managed.
    pub cache_cap_bytes: u64,
}

impl StoragePolicy {
    /// Whether the artifact's lifecycle has settled (`applied`/`discarded`).
    /// A1 keeps every unsettled artifact behind consent, whatever the
    /// `applied_only` flag says.
    fn state_settled(state: &str) -> bool {
        state == "applied" || state == "discarded"
    }
}

/// The day in ms (the retention horizon's unit).
const DAY_MS: u64 = 24 * 3600 * 1000;

/// Folds the snapshot into a [`CleanupPlan`] (the pure decision, A1).
///
/// Artifacts are planned oldest-first: age candidates (`keep_days`) and
/// quota candidates (`max_total_bytes`, selected until the store is back
/// under the cap) both pass through the consent gate — an artifact
/// referenced by an active session, or one not yet applied/discarded, is
/// planned with `consent_required` and never counted into
/// `reclaimable_bytes`. Orphaned blobs are leak repairs (reversible, no
/// consent). The logs and caches categories plan one bulk item each when
/// their caps are exceeded. Worktrees and the database are report-only.
#[must_use]
pub fn plan_cleanup(policy: &StoragePolicy, snapshot: &UsageSnapshot) -> CleanupPlan {
    let mut items: Vec<CleanupItem> = Vec::new();
    let mut reclaimable = 0_u64;
    let mut consent_bytes = 0_u64;

    // The age horizon is relative: an artifact older than `keep_days`
    // (its age vs the snapshot's `now`) is a candidate. `keep_days = 0`
    // keeps everything by age.
    let horizon_age_ms = u64::from(policy.artifacts_keep_days).saturating_mul(DAY_MS);
    let age_cleanup_on = policy.artifacts_keep_days > 0;

    // Oldest first (descending age, id as the deterministic tie-break), so
    // both the plan's order and the quota walk are deterministic (INV-14:
    // the same facts answer the same plan).
    let mut facts: Vec<&ArtifactFact> = snapshot.artifacts.iter().collect();
    facts.sort_by(|a, b| b.age_ms.cmp(&a.age_ms).then_with(|| a.id.cmp(&b.id)));

    let total_bytes = snapshot.artifacts.iter().map(|f| f.size).sum::<u64>();
    let over_quota =
        policy.artifacts_max_total_bytes > 0 && total_bytes > policy.artifacts_max_total_bytes;
    // The quota walk stops once the selected bytes bring the store under
    // the cap; consent-gated artifacts are never counted as freed (the
    // executor refuses them without consent — counting them would lie).
    let mut quota_remaining = if over_quota {
        total_bytes - policy.artifacts_max_total_bytes
    } else {
        0
    };

    for fact in facts {
        // The applied-only rule narrows the plan's candidate set to settled
        // lifecycles; widening it (false) adds the unapplied ones — which
        // A1 keeps behind consent either way.
        let settled = StoragePolicy::state_settled(&fact.state);
        if policy.artifacts_applied_only && !settled {
            continue;
        }
        let by_age = age_cleanup_on && fact.age_ms >= horizon_age_ms;
        let by_quota = quota_remaining > 0;
        if !by_age && !by_quota {
            continue;
        }
        let consent_required = fact.referenced_by_active_session || !settled;
        let reason = if by_age {
            CleanupReason::RetentionAge {
                keep_days: policy.artifacts_keep_days,
            }
        } else {
            CleanupReason::Quota {
                max_bytes: policy.artifacts_max_total_bytes,
            }
        };
        items.push(CleanupItem {
            category: StorageCategory::Artifacts,
            target: fact.id.clone(),
            name: fact.name.clone(),
            bytes: fact.size,
            reason,
            consent_required,
            reversible: true,
        });
        if consent_required {
            consent_bytes = consent_bytes.saturating_add(fact.size);
        } else {
            reclaimable = reclaimable.saturating_add(fact.size);
            if by_quota {
                quota_remaining = quota_remaining.saturating_sub(fact.size);
            }
        }
    }

    // Orphaned blobs: leaks, repaired reversibly (INV-12), no consent —
    // no row means no session reference by construction.
    for orphan in &snapshot.orphan_blobs {
        items.push(CleanupItem {
            category: StorageCategory::Artifacts,
            target: orphan.sha256.clone(),
            name: String::new(),
            bytes: orphan.size,
            reason: CleanupReason::OrphanedBlob,
            consent_required: false,
            reversible: true,
        });
        reclaimable = reclaimable.saturating_add(orphan.size);
    }

    // The bulk categories: one item each, flagged irreversible (INV-12's
    // "or clearly flagged as irreversible" — rolls and charts are
    // regenerable, never user content).
    for usage in &snapshot.categories {
        match usage.category {
            StorageCategory::Logs => {
                if policy.logs_max_total_bytes > 0 && usage.bytes > policy.logs_max_total_bytes {
                    let reclaim = usage.bytes - policy.logs_max_total_bytes;
                    items.push(CleanupItem {
                        category: StorageCategory::Logs,
                        target: "logs:oldest-rolls".to_string(),
                        name: String::new(),
                        bytes: reclaim,
                        reason: CleanupReason::LogCap {
                            max_bytes: policy.logs_max_total_bytes,
                        },
                        consent_required: false,
                        reversible: false,
                    });
                    reclaimable = reclaimable.saturating_add(reclaim);
                }
            }
            StorageCategory::Caches => {
                if policy.cache_cap_bytes > 0 && usage.bytes > policy.cache_cap_bytes {
                    let reclaim = usage.bytes - policy.cache_cap_bytes;
                    items.push(CleanupItem {
                        category: StorageCategory::Caches,
                        target: "caches:lru-eviction".to_string(),
                        name: String::new(),
                        bytes: reclaim,
                        reason: CleanupReason::CacheEviction {
                            max_bytes: policy.cache_cap_bytes,
                        },
                        consent_required: false,
                        reversible: false,
                    });
                    reclaimable = reclaimable.saturating_add(reclaim);
                }
            }
            // Report-only categories (M68/M82 and M12 T4 own their verbs).
            StorageCategory::Worktrees | StorageCategory::Database | StorageCategory::Artifacts => {
            }
        }
    }

    CleanupPlan {
        items,
        reclaimable_bytes: reclaimable,
        consent_required_bytes: consent_bytes,
    }
}
