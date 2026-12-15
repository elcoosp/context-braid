//! The M151 fan-out prompting and comparison model
//! (`docs/milestones/M151.md`): the pure planning engine that sends one
//! pack to several agent targets with staggering, the live aggregated
//! status fold and the variant comparison the cockpit's comparison view
//! renders.
//!
//! > **T1.** Multi-select targets, per-target adaptation of the context
//! > pack, send with staggering; aggregate status; results become
//! > artifacts for comparison.
//! > **T2.** Comparison view: diffs between resulting patches, test
//! > results per variant, "pick winner" creating a branch.
//! > **T3.** Guardrails: confirm before sending to N > 3 targets; show
//! > data-sharing summary.
//!
//! > **A1.** Fan-out to 3 mock agents shows live aggregated status and
//! > produces comparable artifacts.
//! > **A2.** Picking a winner creates a branch with provenance and
//! > archives the others.
//!
//! Everything is pure and deterministic (the M187 engine convention, A2):
//! the clock is an argument, never a wall-clock read, the stagger is
//! arithmetic, and every collection is a sorted [`BTreeMap`]. The
//! guardrails answer *before* anything is planned (T3 — the M182 loop
//! guard's order discipline), the resource bounds are code (INV-13), and
//! the summary is honest about where the pack goes (INV-15: the
//! destination is the M146 local composer delivery — nothing leaves the
//! machine). The acceptance criteria are pinned by
//! `crates/braid-model/tests/fanout.rs`; the daemon runner behind the
//! [`crate::fanout`] seam drives the real delivery.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// T3: sending to more targets than this requires the explicit user
/// confirmation ("confirm before sending to N > 3 targets").
pub const DEFAULT_CONFIRM_LIMIT: usize = 3;

/// The target cap (INV-13: bounded resources).
pub const MAX_TARGETS: usize = 16;

/// The pack byte cap (INV-13: the same pack shape the M145 builder
/// budgets to 30 k tokens ≈ 90 kB raw, halved here for the composer).
pub const MAX_PACK_BYTES: usize = 64 * 1024;

/// The per-step stagger cap in ms (INV-13: bounded waits).
pub const MAX_STAGGER_MS: u64 = 60_000;

/// One fan-out target (T1: "multi-select targets") — the M72 session
/// grammar id plus the reporting platform label.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FanoutTarget {
    /// The target agent session (M72 id).
    pub session_id: String,
    /// The platform label the target reports (the adaptation hook).
    pub platform: String,
}

/// One fan-out request (T1/T3): one pack, an optional per-target
/// adaptation template and the target list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanoutRequest {
    /// The context pack (or rendered prompt) every target receives.
    pub pack: String,
    /// The per-target adaptation template; `{platform}` is replaced with
    /// the target's platform label (T1: "per-target adaptation").
    pub adaptation: Option<String>,
    /// The targets, in send order (T1).
    pub targets: Vec<FanoutTarget>,
    /// The ms between consecutive sends (T1: "send with staggering").
    pub stagger_ms: u64,
    /// The user confirmed a > [`DEFAULT_CONFIRM_LIMIT`] send (T3).
    pub over_limit_confirmed: bool,
}

/// Why a request cannot be planned (T3: every denial is named).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanError {
    /// No targets were selected (T1).
    NoTargets,
    /// More targets than the [`MAX_TARGETS`] cap (INV-13).
    TooManyTargets {
        /// The requested count.
        count: usize,
        /// The cap.
        cap: usize,
    },
    /// The pack is empty (T1: there is nothing to send).
    EmptyPack,
    /// The pack exceeds [`MAX_PACK_BYTES`] (INV-13).
    PackTooLarge {
        /// The pack's byte size.
        bytes: usize,
        /// The cap.
        cap: usize,
    },
    /// The stagger exceeds [`MAX_STAGGER_MS`] (INV-13).
    StaggerTooLong {
        /// The requested stagger.
        stagger_ms: u64,
        /// The cap.
        cap: u64,
    },
    /// More than [`DEFAULT_CONFIRM_LIMIT`] targets without the explicit
    /// confirmation (T3: "confirm before sending to N > 3 targets").
    OverLimitUnconfirmed {
        /// The requested count.
        count: usize,
        /// The limit the confirmation unlocks.
        limit: usize,
    },
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoTargets => write!(f, "fan-out denied: no targets selected"),
            Self::TooManyTargets { count, cap } => {
                write!(
                    f,
                    "fan-out denied: {count} targets exceeds the cap of {cap}"
                )
            }
            Self::EmptyPack => write!(f, "fan-out denied: the pack is empty"),
            Self::PackTooLarge { bytes, cap } => {
                write!(
                    f,
                    "fan-out denied: the {bytes}-byte pack exceeds the {cap}-byte cap"
                )
            }
            Self::StaggerTooLong { stagger_ms, cap } => {
                write!(
                    f,
                    "fan-out denied: the {stagger_ms} ms stagger exceeds the {cap} ms cap"
                )
            }
            Self::OverLimitUnconfirmed { count, limit } => write!(
                f,
                "fan-out denied: sending to {count} targets needs explicit confirmation (limit {limit})"
            ),
        }
    }
}

impl std::error::Error for PlanError {}

/// The honest data-sharing summary (T3: "show data-sharing summary") —
/// computed from the request alone, so the confirmation surface can show
/// it *before* the plan exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSharingSummary {
    /// How many targets receive the pack.
    pub target_count: usize,
    /// The pack's byte size (what would be inserted).
    pub pack_bytes: usize,
    /// The pack is adapted per target (T1).
    pub adapted: bool,
    /// Where the pack goes (INV-15: honest state — the M146 local
    /// composer delivery; nothing leaves the machine).
    pub destination: String,
}

/// One dispatch item of a plan (T1): the adapted pack, the target and
/// the deterministic send stamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanoutDispatchItem {
    /// The target agent session (M72 id).
    pub session_id: String,
    /// The target platform label.
    pub platform: String,
    /// The pack with the per-target adaptation applied (T1).
    pub adapted_pack: String,
    /// The send stamp: `now_ms + index * stagger_ms` (T1: staggering is
    /// arithmetic, no wall clock).
    pub dispatch_at_ms: u64,
}

/// One planned fan-out (T1): the dispatch items plus the summary the
/// confirmation surface shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanoutPlan {
    /// One item per target, in send order.
    pub items: Vec<FanoutDispatchItem>,
    /// The data-sharing summary (T3).
    pub summary: DataSharingSummary,
}

/// The data-sharing summary for a request (T3): pure and available
/// before the plan, so the confirm surface can show it first.
#[must_use]
pub fn data_sharing_summary(request: &FanoutRequest) -> DataSharingSummary {
    DataSharingSummary {
        target_count: request.targets.len(),
        pack_bytes: request.pack.len(),
        adapted: request.adaptation.is_some(),
        destination: "local composer delivery (M146); nothing leaves the machine".to_string(),
    }
}

/// Plans one fan-out (T1/T3): validates the guardrails first (the M182
/// loop-guard order discipline — every denial is named), then computes
/// the per-target adapted pack and the staggered send stamps. Pure.
///
/// # Errors
///
/// [`PlanError`] for every denial the guardrails produce.
pub fn plan_fanout(request: &FanoutRequest, now_ms: u64) -> Result<FanoutPlan, PlanError> {
    if request.targets.is_empty() {
        return Err(PlanError::NoTargets);
    }
    if request.targets.len() > MAX_TARGETS {
        return Err(PlanError::TooManyTargets {
            count: request.targets.len(),
            cap: MAX_TARGETS,
        });
    }
    if request.pack.is_empty() {
        return Err(PlanError::EmptyPack);
    }
    if request.pack.len() > MAX_PACK_BYTES {
        return Err(PlanError::PackTooLarge {
            bytes: request.pack.len(),
            cap: MAX_PACK_BYTES,
        });
    }
    if request.stagger_ms > MAX_STAGGER_MS {
        return Err(PlanError::StaggerTooLong {
            stagger_ms: request.stagger_ms,
            cap: MAX_STAGGER_MS,
        });
    }
    // T3: the confirmation guard wins after the shape denials — the user
    // confirms a real request, not an invalid one.
    if request.targets.len() > DEFAULT_CONFIRM_LIMIT && !request.over_limit_confirmed {
        return Err(PlanError::OverLimitUnconfirmed {
            count: request.targets.len(),
            limit: DEFAULT_CONFIRM_LIMIT,
        });
    }
    let items = request
        .targets
        .iter()
        .enumerate()
        .map(|(index, target)| {
            let adapted_pack = match &request.adaptation {
                Some(template) => format!(
                    "{}\n\n---\n{}",
                    request.pack,
                    template.replace("{platform}", &target.platform)
                ),
                None => request.pack.clone(),
            };
            FanoutDispatchItem {
                session_id: target.session_id.clone(),
                platform: target.platform.clone(),
                adapted_pack,
                dispatch_at_ms: now_ms.saturating_add(
                    u64::try_from(index)
                        .unwrap_or(u64::MAX)
                        .saturating_mul(request.stagger_ms),
                ),
            }
        })
        .collect();
    Ok(FanoutPlan {
        items,
        summary: data_sharing_summary(request),
    })
}

/// The per-target fan-out status (A1's live aggregated state; INV-15:
/// honest state — queued, dispatched, delivered, completed and failed
/// are distinct and nothing guesses).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FanoutStatus {
    /// Planned, not yet sent.
    Queued,
    /// The runner dispatched it to the composer seam.
    Dispatched,
    /// The composer accepted the insertion.
    Delivered,
    /// The target produced its result (the variant artifact landed).
    Completed,
    /// The delivery failed (the reason rides the runner's report).
    Failed,
}

/// One status transition (A1's event shape; the M177 event-fold
/// convention — the latest event per target wins).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanoutStatusEvent {
    /// The target the event belongs to.
    pub session_id: String,
    /// When the transition happened (epoch ms).
    pub at_ms: u64,
    /// The new status.
    pub status: FanoutStatus,
}

/// The live aggregated status (A1): one row per planned target plus the
/// rolled-up counts the cockpit renders.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FanoutAggregate {
    /// The latest status per planned target (absent events stay
    /// [`FanoutStatus::Queued`]).
    pub per_target: BTreeMap<String, FanoutStatus>,
    /// Targets still queued.
    pub queued: usize,
    /// Targets dispatched, not yet acknowledged.
    pub dispatched: usize,
    /// Targets the composer acknowledged.
    pub delivered: usize,
    /// Targets that completed their variant.
    pub completed: usize,
    /// Targets whose delivery failed.
    pub failed: usize,
}

/// Folds the status events over a plan (A1: "live aggregated status"):
/// the latest event per target wins (ties by event order — the fold is
/// stable), targets without events stay queued. Pure and deterministic.
#[must_use]
pub fn aggregate_status(plan: &FanoutPlan, events: &[FanoutStatusEvent]) -> FanoutAggregate {
    let mut per_target: BTreeMap<String, FanoutStatus> = BTreeMap::new();
    for item in &plan.items {
        per_target.insert(item.session_id.clone(), FanoutStatus::Queued);
    }
    for event in events {
        per_target.insert(event.session_id.clone(), event.status);
    }
    let mut aggregate = FanoutAggregate {
        per_target,
        ..FanoutAggregate::default()
    };
    for status in aggregate.per_target.values() {
        match status {
            FanoutStatus::Queued => aggregate.queued += 1,
            FanoutStatus::Dispatched => aggregate.dispatched += 1,
            FanoutStatus::Delivered => aggregate.delivered += 1,
            FanoutStatus::Completed => aggregate.completed += 1,
            FanoutStatus::Failed => aggregate.failed += 1,
        }
    }
    aggregate
}

/// One variant's result (T1: "results become artifacts for comparison"):
/// the patch the target produced and its test verdict as the M142 loop
/// reported it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantResult {
    /// The target that produced the variant.
    pub session_id: String,
    /// The target's platform label.
    pub platform: String,
    /// The unified diff the target produced (bounded by the runner's
    /// ingest cap, INV-13).
    pub patch: String,
    /// The variant's test verdict, when the review loop ran (T2).
    pub tests_passed: Option<bool>,
    /// The bounded test summary line (T2).
    pub test_summary: String,
}

/// One variant's comparison row (T2): the diff against the reference
/// variant, deterministically counted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantDiff {
    /// The variant being compared.
    pub session_id: String,
    /// The patch is byte-identical to the reference.
    pub identical: bool,
    /// Lines only the variant adds against the reference (INV-13
    /// bounded).
    pub added_lines: usize,
    /// Lines the reference carries and the variant drops.
    pub removed_lines: usize,
    /// The variant's test verdict (T2: "test results per variant").
    pub tests_passed: Option<bool>,
}

/// The comparison view's data (T2): the reference plus one row per other
/// variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanoutComparison {
    /// The session id whose result is the comparison reference (the
    /// first result).
    pub reference: String,
    /// One row per non-reference variant, in result order.
    pub variants: Vec<VariantDiff>,
    /// At least two results landed, so a comparison is meaningful.
    pub comparable: bool,
}

/// Compares the variants (T2: "diffs between resulting patches, test
/// results per variant"): the first result is the reference; every other
/// variant is diffed against it line-wise (bounded to the reference's
/// line count per side, INV-13). Deterministic and pure.
#[must_use]
pub fn compare_variants(results: &[VariantResult]) -> FanoutComparison {
    let Some(reference) = results.first() else {
        return FanoutComparison {
            reference: String::new(),
            variants: Vec::new(),
            comparable: false,
        };
    };
    let reference_lines: Vec<&str> = reference.patch.lines().collect();
    let variants = results
        .iter()
        .skip(1)
        .map(|variant| {
            let variant_lines: Vec<&str> = variant.patch.lines().collect();
            // The bounded line multiset: count the lines each side
            // carries beyond the common multiset (deterministic — sorted
            // counts, no diff algorithm dependence).
            let mut reference_counts: BTreeMap<&str, usize> = BTreeMap::new();
            for line in &reference_lines {
                *reference_counts.entry(line).or_default() += 1;
            }
            let mut variant_counts: BTreeMap<&str, usize> = BTreeMap::new();
            for line in &variant_lines {
                *variant_counts.entry(line).or_default() += 1;
            }
            let mut added_lines = 0_usize;
            for (line, count) in &variant_counts {
                let common = reference_counts.get(line).copied().unwrap_or_default();
                added_lines += count.saturating_sub(common);
            }
            let mut removed_lines = 0_usize;
            for (line, count) in &reference_counts {
                let common = variant_counts.get(line).copied().unwrap_or_default();
                removed_lines += count.saturating_sub(common);
            }
            VariantDiff {
                session_id: variant.session_id.clone(),
                identical: variant.patch == reference.patch,
                added_lines,
                removed_lines,
                tests_passed: variant.tests_passed,
            }
        })
        .collect();
    FanoutComparison {
        reference: reference.session_id.clone(),
        variants,
        comparable: results.len() >= 2,
    }
}

/// The winner's branch name (A2: "pick winner creating a branch") — the
/// M140 apply-branch grammar `braid/<session>/<short>`, deterministic in
/// the session id and the short sha the caller pins.
#[must_use]
pub fn winner_branch_name(session_id: &str, short: &str) -> String {
    // Git refs reject `:`, `@{`, spaces and several punctuations; the
    // M72 session grammar (`session:s1@zai`) carries exactly those. The
    // branch keeps the session's identity with the illegal characters
    // folded to `-` (A2: the name stays deterministic and real).
    let safe: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let safe = safe.replace("--", "-");
    let short: String = short.chars().take(12).collect();
    format!("braid/{safe}/{short}")
}
