//! The M204 update planner (`docs/milestones/M204.md` T2/T3): the
//! pure decision layer between a verified registry index and the client's
//! installed packs.
//!
//! > **T2.** Adapter packs are data-only by default and auto-updatable;
//! > plugins with code require explicit user approval per version.
//! > **T3.** In-app browse/install/update/remove with permission diff;
//! > offline-safe.
//!
//! [`plan_updates`] is exact and side-effect free: it never plans a
//! downgrade (A1), never fetches a pack the client does not run, stays
//! silent when the installed version already matches, plans
//! [`UpdateActionKind::Apply`] for newer adapter packs (data-only, T2)
//! and [`UpdateActionKind::NeedsApproval`] for plugin versions the user
//! has not approved at that exact `id@version` — with the T3 permission
//! diff attached for the install/update UI.

use super::{EntryKind, VerifiedIndex};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeSet;

/// One installed pack the planner compares against the registry (the
/// client's local install state; the T3 browse/install surface keeps
/// it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InstalledPack {
    /// The installed pack id.
    pub id: String,
    /// What was installed.
    pub kind: EntryKind,
    /// The installed version.
    pub version: String,
    /// The permissions the installed version declared (the diff base).
    pub permissions: Vec<String>,
}

/// The permission difference between the installed version and the
/// offered one (T3: "permission diff" — what the install/update UI
/// shows before the user approves).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PermissionDiff {
    /// Permissions the new version adds.
    pub added: Vec<String>,
    /// Permissions the new version drops.
    pub removed: Vec<String>,
}

/// What the client should do about one pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateActionKind {
    /// Apply the update (auto-updatable adapters, or a plugin version
    /// the user approved — T2).
    Apply,
    /// The pack's code changed: show the permission diff and wait for
    /// the per-version approval (T2).
    NeedsApproval,
    /// The kill switch names this pack: remove it (T3 "remove", T1).
    Kill,
}

impl std::fmt::Display for UpdateActionKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Apply => f.write_str("apply"),
            Self::NeedsApproval => f.write_str("needs-approval"),
            Self::Kill => f.write_str("kill"),
        }
    }
}

/// One planned action for one pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UpdateAction {
    /// The pack id.
    pub id: String,
    /// The decision.
    pub kind: UpdateActionKind,
    /// The installed version (absent for fresh installs).
    pub from_version: Option<String>,
    /// The offered version.
    pub to_version: Option<String>,
    /// The permission diff the UI shows (T3).
    pub diff: PermissionDiff,
    /// The kill-switch reason for [`UpdateActionKind::Kill`] actions
    /// (empty otherwise).
    pub reason: String,
}

/// The registry's version rule: numeric segment comparison
/// (`MAJOR.MINOR.PATCH`, non-numeric suffixes ignored, the same rule
/// the M22 updater uses), with one registry-specific tie-break — when
/// every present segment is equal, the version with fewer segments
/// sorts older (`1.2` < `1.2.0`), so a registry republication can never
/// plan a downgrade to a truncated version.
#[must_use]
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let parse = |raw: &str| -> Vec<u64> {
        raw.split('.')
            .map(|part| {
                part.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse::<u64>()
                    .unwrap_or(0)
            })
            .collect()
    };
    let (left, right) = (parse(a), parse(b));
    let len = left.len().max(right.len());
    for index in 0..len {
        let l = left.get(index).copied().unwrap_or(0);
        let r = right.get(index).copied().unwrap_or(0);
        if l != r {
            return l.cmp(&r);
        }
    }
    left.len().cmp(&right.len())
}

/// Plans the actions the client should take against the verified index
/// (T2/T3). The kill switch removes revoked packs first; newer adapter
/// packs auto-apply; newer plugin versions wait for the `id@version`
/// approval (with the permission diff attached); an unchanged or
/// locally newer version plans nothing; a pack the client does not run
/// is never fetched silently.
#[must_use]
pub fn plan_updates(
    verified: &VerifiedIndex,
    installed: &[InstalledPack],
    approvals: &BTreeSet<String>,
) -> Vec<UpdateAction> {
    let mut actions = Vec::new();

    // T1 kill switch over the installed set: removal is planned before
    // any install/update decision.
    for pack in installed {
        if let Some(revocation) = verified.index.revoked.iter().find(|r| r.id == pack.id) {
            actions.push(UpdateAction {
                id: pack.id.clone(),
                kind: UpdateActionKind::Kill,
                from_version: Some(pack.version.clone()),
                to_version: None,
                diff: PermissionDiff::default(),
                reason: revocation.reason.clone(),
            });
        }
    }

    for entry in &verified.index.entries {
        let Some(pack) = installed.iter().find(|p| p.id == entry.id) else {
            // T3 browse/install: a fresh plugin install always surfaces
            // its permission diff for approval before the first run; a
            // fresh adapter pack is installed through the browse UI and
            // is never fetched silently by the planner.
            if entry.kind == EntryKind::Plugin {
                actions.push(UpdateAction {
                    id: entry.id.clone(),
                    kind: UpdateActionKind::NeedsApproval,
                    from_version: None,
                    to_version: Some(entry.version.clone()),
                    diff: PermissionDiff {
                        added: entry.permissions.clone(),
                        removed: Vec::new(),
                    },
                    reason: String::new(),
                });
            }
            continue;
        };

        if !compare_versions(&entry.version, &pack.version).is_gt() {
            // Same version or locally newer: the registry never
            // downgrades (A1).
            continue;
        }

        if entry.kind == EntryKind::Adapter {
            actions.push(UpdateAction {
                id: entry.id.clone(),
                kind: UpdateActionKind::Apply,
                from_version: Some(pack.version.clone()),
                to_version: Some(entry.version.clone()),
                diff: PermissionDiff::default(),
                reason: String::new(),
            });
            continue;
        }

        let approval_key = format!("{}@{}", entry.id, entry.version);
        let approved = approvals.contains(&approval_key);
        actions.push(UpdateAction {
            id: entry.id.clone(),
            kind: if approved {
                UpdateActionKind::Apply
            } else {
                UpdateActionKind::NeedsApproval
            },
            from_version: Some(pack.version.clone()),
            to_version: Some(entry.version.clone()),
            diff: permission_diff(&pack.permissions, &entry.permissions),
            reason: String::new(),
        });
    }
    actions
}

/// The added/removed permission sets between two versions (T3).
fn permission_diff(old: &[String], new: &[String]) -> PermissionDiff {
    PermissionDiff {
        added: new.iter().filter(|p| !old.contains(p)).cloned().collect(),
        removed: old.iter().filter(|p| !new.contains(p)).cloned().collect(),
    }
}
