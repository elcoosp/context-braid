//! The M156 cleanup-planner acceptance tests (`docs/milestones/M156.md`).
//!
//! The planner is the pure decision core the janitor, the `storage.*` wire
//! methods and the `braid storage` verb all fold into their real edges; A1
//! is pinned here at the decision level and again end-to-end through the
//! real wire in `crates/braid-daemon/tests/storage_wire.rs`.
//!
//! A1 (`docs/milestones/M156.md`): "Janitor never deletes artifacts
//! referenced by active sessions or unapplied items without consent." The
//! plan that reaches the executor must therefore carry every such artifact
//! as `consent_required` — the executor refuses unconsented plans that
//! contain one.

use braid_model::storage_policy::{
    ArtifactFact, CategoryUsage, CleanupReason, OrphanBlob, StorageCategory, StoragePolicy,
    UsageSnapshot, plan_cleanup,
};

const APPLIED: &str = "applied";
const DISCARDED: &str = "discarded";
const RECEIVED: &str = "received";
const INSPECTED: &str = "inspected";

fn fact(id: &str, size: u64, age_ms: u64, state: &str, active: bool) -> ArtifactFact {
    ArtifactFact {
        id: id.to_string(),
        name: format!("{id}.zip"),
        sha256: format!("{id:0>64}"),
        size,
        age_ms,
        state: state.to_string(),
        referenced_by_active_session: active,
    }
}

fn policy() -> StoragePolicy {
    StoragePolicy {
        artifacts_keep_days: 30,
        artifacts_max_total_bytes: 0,
        artifacts_applied_only: true,
        logs_max_total_bytes: 0,
        cache_cap_bytes: 0,
    }
}

fn snapshot(artifacts: Vec<ArtifactFact>) -> UsageSnapshot {
    UsageSnapshot {
        now_ms: 60 * DAY,
        categories: Vec::new(),
        artifacts,
        orphan_blobs: Vec::new(),
    }
}

/// The day in ms (the fixtures' age unit).
const DAY: u64 = 24 * 3600 * 1000;

/// A1, part one: an artifact referenced by an active session is never an
/// auto item — it only ever appears behind consent.
#[test]
fn a1_referenced_by_active_session_requires_consent() {
    let old_applied_active = fact("old-applied-active", 100, 45 * DAY, APPLIED, true);
    let plan = plan_cleanup(&policy(), &snapshot(vec![old_applied_active]));
    assert!(
        plan.items.iter().all(|item| item.consent_required),
        "every item for an active-session artifact requires consent"
    );
    assert_eq!(plan.reclaimable_bytes, 0, "nothing auto-reclaimable");
    assert_eq!(plan.consent_required_bytes, 100);
}

/// A1, part two: an unapplied (received/inspected) artifact is never an
/// auto item either — even past the retention horizon and unreferenced.
#[test]
fn a1_unapplied_items_require_consent() {
    let old_received = fact("old-received", 10, 45 * DAY, RECEIVED, false);
    let old_inspected = fact("old-inspected", 20, 45 * DAY, INSPECTED, false);
    // `applied_only = false` widens the plan's candidate set to the
    // unapplied artifacts — A1 still keeps every one of them behind
    // consent (the flag never overrides the gate).
    let mut p = policy();
    p.artifacts_applied_only = false;
    let plan = plan_cleanup(&p, &snapshot(vec![old_received, old_inspected]));
    assert_eq!(plan.items.len(), 2, "unapplied candidates join the plan");
    assert!(
        plan.items.iter().all(|item| item.consent_required),
        "unapplied artifacts stay behind consent"
    );
    assert_eq!(plan.reclaimable_bytes, 0);
}

/// The applied-only default: applied artifacts past the retention horizon
/// become reversible auto items; the executor stages them into the undo
/// window's trash (INV-12).
#[test]
fn applied_past_retention_is_a_reversible_auto_item() {
    let old = fact("old-applied", 512, 45 * 24 * 3600 * 1000, APPLIED, false);
    let young = fact("young-applied", 256, 2 * DAY, APPLIED, false);
    let plan = plan_cleanup(&policy(), &snapshot(vec![old.clone(), young]));
    assert_eq!(plan.items.len(), 1, "only the old applied artifact plans");
    let item = &plan.items[0];
    assert_eq!(item.target, old.id);
    assert!(!item.consent_required);
    assert!(item.reversible, "artifact items stage into the trash");
    assert_eq!(item.bytes, 512);
    assert_eq!(plan.reclaimable_bytes, 512);
    assert!(matches!(item.reason, CleanupReason::RetentionAge { .. }));
}

/// `keep_days = 0` means never auto-clean by age.
#[test]
fn keep_days_zero_disables_age_cleanup() {
    let old = fact("old-applied", 512, 400 * DAY, APPLIED, false);
    let mut p = policy();
    p.artifacts_keep_days = 0;
    let plan = plan_cleanup(&p, &snapshot(vec![old]));
    assert!(plan.items.is_empty());
    assert_eq!(plan.reclaimable_bytes, 0);
}

/// `applied_only = false` widens auto cleanup to discarded artifacts (the
/// M131 prune's own domain) — received/inspected stay behind consent (A1).
#[test]
fn applied_only_false_includes_discarded_but_never_unapplied() {
    let old_discarded = fact("old-discarded", 32, 45 * DAY, DISCARDED, false);
    let old_received = fact("old-received", 16, 45 * DAY, RECEIVED, false);
    let mut p = policy();
    p.artifacts_applied_only = false;
    let plan = plan_cleanup(&p, &snapshot(vec![old_discarded.clone(), old_received]));
    let auto: Vec<&str> = plan
        .items
        .iter()
        .filter(|item| !item.consent_required)
        .map(|item| item.target.as_str())
        .collect();
    assert_eq!(auto, vec![old_discarded.id.as_str()]);
}

/// The quota policy (`keep N GB`): over budget, the oldest eligible
/// artifacts are selected first until the store is back under the cap —
/// with A1's consent gate untouched.
#[test]
fn quota_selects_oldest_first_until_under_budget() {
    let mut p = policy();
    p.artifacts_keep_days = 0; // age cleanup off — the quota walk only
    p.artifacts_applied_only = false;
    p.artifacts_max_total_bytes = 600;
    // Over budget by 1200 - 600 = 600 bytes. The active-session artifact
    // is quota-eligible but stays behind consent (A1) and is never
    // counted as freed; the two settled artifacts cover the overage.
    let referenced = fact("referenced", 500, 40 * DAY, DISCARDED, true);
    let old_discarded = fact("old-discarded", 400, 30 * DAY, DISCARDED, false);
    let newer_discarded = fact("newer-discarded", 400, 5 * DAY, DISCARDED, false);
    let plan = plan_cleanup(
        &p,
        &snapshot(vec![
            referenced.clone(),
            old_discarded.clone(),
            newer_discarded.clone(),
        ]),
    );
    let auto: Vec<&str> = plan
        .items
        .iter()
        .filter(|item| !item.consent_required)
        .map(|item| item.target.as_str())
        .collect();
    assert_eq!(
        auto,
        vec![old_discarded.id.as_str(), newer_discarded.id.as_str()]
    );
    assert_eq!(plan.reclaimable_bytes, 800);
    let consent: Vec<&str> = plan
        .items
        .iter()
        .filter(|item| item.consent_required)
        .map(|item| item.target.as_str())
        .collect();
    assert_eq!(consent, vec![referenced.id.as_str()]);
    assert_eq!(plan.consent_required_bytes, 500);
}

/// The logs cap (`[logs].max_total_mb`, echoed into the storage view's
/// policy column): an over-cap logs category plans one bulk item — the
/// delete is real and irreversible, so the item is flagged as such (INV-12:
/// "or clearly flagged as irreversible").
#[test]
fn over_cap_logs_plan_an_irreversible_bulk_item() {
    let mut p = policy();
    p.logs_max_total_bytes = 1024;
    let mut snap = snapshot(Vec::new());
    snap.categories.push(CategoryUsage {
        category: StorageCategory::Logs,
        bytes: 4096,
        items: 7,
        oldest_age_ms: Some(90 * DAY),
        newest_age_ms: Some(1000),
    });
    let plan = plan_cleanup(&p, &snap);
    assert_eq!(plan.items.len(), 1);
    let item = &plan.items[0];
    assert_eq!(item.category, StorageCategory::Logs);
    assert!(!item.reversible, "log rolls are regenerable, not undoable");
    assert!(!item.consent_required, "log rolls never hold user data");
    assert_eq!(item.bytes, 4096 - 1024);
    assert!(matches!(item.reason, CleanupReason::LogCap { .. }));
    assert_eq!(plan.reclaimable_bytes, 4096 - 1024);
}

/// The cache cap: an over-cap caches category plans the M109 LRU eviction
/// (per-repo stems only — H-032 rides the executor) as an irreversible
/// item; regenerable charts are never user data.
#[test]
fn over_cap_caches_plan_the_lru_eviction_item() {
    let mut p = policy();
    p.cache_cap_bytes = 1_000_000;
    let mut snap = snapshot(Vec::new());
    snap.categories.push(CategoryUsage {
        category: StorageCategory::Caches,
        bytes: 2_500_000,
        items: 12,
        oldest_age_ms: Some(30 * DAY),
        newest_age_ms: Some(1000),
    });
    let plan = plan_cleanup(&p, &snap);
    assert_eq!(plan.items.len(), 1);
    let item = &plan.items[0];
    assert_eq!(item.category, StorageCategory::Caches);
    assert!(!item.reversible && !item.consent_required);
    assert!(matches!(item.reason, CleanupReason::CacheEviction { .. }));
}

/// Orphaned CAS blobs (a leak, M131 A3) plan as reversible auto items —
/// no row references them, so no session can lose data.
#[test]
fn orphan_blobs_are_reversible_auto_items() {
    let mut snap = snapshot(Vec::new());
    snap.orphan_blobs.push(OrphanBlob {
        sha256: "a".repeat(64),
        size: 77,
        age_ms: 10 * DAY,
    });
    let plan = plan_cleanup(&policy(), &snap);
    assert_eq!(plan.items.len(), 1);
    let item = &plan.items[0];
    assert_eq!(item.category, StorageCategory::Artifacts);
    assert!(item.reversible && !item.consent_required);
    assert!(matches!(item.reason, CleanupReason::OrphanedBlob));
    assert_eq!(plan.reclaimable_bytes, 77);
}

/// The report-only categories (worktrees, database) never produce items:
/// worktree removal is the M68/M82 verb with its own guardrails, the DB
/// reclaims space through `braid db vacuum` (M12 T4). The storage view
/// still shows their sizes.
#[test]
fn worktrees_and_database_are_report_only() {
    let mut snap = snapshot(Vec::new());
    snap.categories.push(CategoryUsage {
        category: StorageCategory::Worktrees,
        bytes: 987_654_321,
        items: 3,
        oldest_age_ms: Some(200 * DAY),
        newest_age_ms: Some(1000),
    });
    snap.categories.push(CategoryUsage {
        category: StorageCategory::Database,
        bytes: 12_345,
        items: 1,
        oldest_age_ms: None,
        newest_age_ms: None,
    });
    let plan = plan_cleanup(&policy(), &snap);
    assert!(plan.items.is_empty());
    assert_eq!(plan.reclaimable_bytes, 0);
}

/// The category vocabulary round-trips (the wire renders the raw names).
#[test]
fn category_vocabulary_round_trips() {
    for category in [
        StorageCategory::Artifacts,
        StorageCategory::Worktrees,
        StorageCategory::Logs,
        StorageCategory::Caches,
        StorageCategory::Database,
    ] {
        assert_eq!(StorageCategory::parse(category.as_str()), Some(category));
    }
    assert_eq!(StorageCategory::parse("nope"), None);
}
