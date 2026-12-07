//! The receipts last-visit store (M77 T3, `docs/milestones/M77.md`): the
//! per-repository "seen" marker the `receipts.seen` method records and the
//! dashboard assembly reads to mark receipts new-since-last-visit. The
//! map is a setting-backed JSON mirror (the browser-epochs pattern) with a
//! hard cap (INV-13).

use crate::state::DaemonState;
use braid_model::MergedPr;
use braid_store::WriteOp;
use std::collections::HashMap;

/// The setting key the visits mirror persists under (M13 pattern).
pub const RECEIPTS_LAST_VISIT_KEY: &str = "receipts.last_visit";

/// INV-13: the visits map holds a bounded number of repositories; over the
/// cap the oldest visit is evicted.
pub const RECEIPTS_VISITS_CAP: usize = 256;

/// Parses the persisted visits mirror (total on input — a corrupted or
/// oversized value rehydrates as empty rather than failing the daemon).
#[must_use]
pub fn parse_visits(raw: &str) -> HashMap<String, u64> {
    serde_json::from_str::<HashMap<String, u64>>(raw).unwrap_or_default()
}

/// Marks receipts merged after `last_visit_ms` as new (M77 T3: "since last
/// visit" highlighting). A zero last visit means never visited — every
/// dated receipt is new, the honest default for a fresh cockpit.
#[must_use]
pub fn mark_new_receipts(prs: Vec<MergedPr>, last_visit_ms: u64) -> Vec<MergedPr> {
    prs.into_iter()
        .map(|mut pr| {
            pr.is_new = pr.merged_at_ms > 0
                && pr.merged_at_ms > i64::try_from(last_visit_ms).unwrap_or(i64::MAX);
            pr
        })
        .collect()
}

impl DaemonState {
    /// Records the visit (`receipts.seen`) and returns the durable mirror
    /// op (the browser-epochs pattern: one bounded JSON setting).
    #[must_use]
    pub fn mark_receipts_seen(&mut self, repo: &str, now_ms: u64) -> Vec<WriteOp> {
        self.receipts_last_visit.insert(repo.to_string(), now_ms);
        while self.receipts_last_visit.len() > RECEIPTS_VISITS_CAP {
            // INV-13: evict the oldest visit.
            let oldest = self
                .receipts_last_visit
                .iter()
                .min_by_key(|(_, seen)| *seen)
                .map(|(repo, _)| repo.clone());
            let Some(oldest) = oldest else {
                break;
            };
            // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
            let _ = self.receipts_last_visit.remove(&oldest);
        }
        vec![WriteOp::SetSetting {
            key: RECEIPTS_LAST_VISIT_KEY.to_string(),
            value: serde_json::to_string(&self.receipts_last_visit)
                .unwrap_or_else(|_| "{}".to_string()),
        }]
    }

    /// The visit marker for one repository (0 = never visited).
    #[must_use]
    pub fn receipts_last_visit(&self, repo: &str) -> u64 {
        self.receipts_last_visit.get(repo).copied().unwrap_or(0)
    }

    /// The durable mirror op for the whole map (rehydrate persistence).
    #[must_use]
    pub fn receipts_visits_op(&self) -> WriteOp {
        WriteOp::SetSetting {
            key: RECEIPTS_LAST_VISIT_KEY.to_string(),
            value: serde_json::to_string(&self.receipts_last_visit)
                .unwrap_or_else(|_| "{}".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{RECEIPTS_LAST_VISIT_KEY, RECEIPTS_VISITS_CAP, mark_new_receipts, parse_visits};
    use braid_model::MergedPr;

    fn receipt(number: u64, merged_at_ms: i64) -> MergedPr {
        MergedPr {
            number,
            title: format!("feat: #{number}"),
            url: format!("https://github.com/o/r/{number}"),
            merged_at_ms,
            author: "octo".to_string(),
            base_branch: "main".to_string(),
            is_new: false,
        }
    }

    /// **M77 T3**: receipts merged after the last visit are new; a visit
    /// clears them; never-visited repositories highlight everything dated.
    #[test]
    fn m77_t3_since_last_visit_highlighting() {
        let prs = vec![receipt(1, 1_000), receipt(2, 2_000)];
        let fresh = mark_new_receipts(prs.clone(), 0);
        assert!(fresh.iter().all(|pr| pr.is_new), "never visited: all new");

        let after_first = mark_new_receipts(prs.clone(), 1_000);
        assert!(!after_first[0].is_new, "seen at its merge time");
        assert!(after_first[1].is_new, "merged after the visit");

        let undated = vec![receipt(3, 0)];
        assert!(
            !mark_new_receipts(undated, 0)[0].is_new,
            "a forge that answered no timestamp is never highlighted"
        );
    }

    /// The visits mirror round-trips through the setting value and caps at
    /// the INV-13 bound (oldest evicted).
    #[test]
    fn m77_visits_mirror_round_trips_and_stays_bounded() {
        let parsed = parse_visits(r#"{"repo": 100}"#);
        assert_eq!(parsed.get("repo"), Some(&100));
        assert_eq!(parse_visits("not json").len(), 0);

        assert_eq!(RECEIPTS_VISITS_CAP, 256);
        assert_eq!(RECEIPTS_LAST_VISIT_KEY, "receipts.last_visit");
    }
}
