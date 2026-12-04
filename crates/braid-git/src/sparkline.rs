//! 30-day commit-velocity sparkline computation with a per-day cache keyed by
//! repository + HEAD commit.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

type SparklineEntry = (String, i64, Vec<u32>);
type SparklineCacheMap = HashMap<String, SparklineEntry>;

fn sparkline_cache() -> &'static Mutex<SparklineCacheMap> {
    static CACHE: OnceLock<Mutex<SparklineCacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Buckets the last 30 days of commit activity reachable from `head_id` into a
/// 30-slot histogram, served from the per-day cache when possible.
pub fn compute_repo_sparkline(
    repo: &gix::Repository,
    head_id: gix::Id<'_>,
    cache_key: &str,
    commit_sha: &str,
    now_sec: i64,
) -> Vec<u32> {
    let today_bucket = now_sec / 86_400;
    if let Some((_, _, cached_spark)) = sparkline_cache()
        .lock()
        .ok()
        .and_then(|g| g.get(cache_key).cloned())
        .filter(|(sha, day, _)| sha == commit_sha && *day == today_bucket)
    {
        return cached_spark;
    }
    let mut sparkline = vec![0u32; 30];
    let cutoff = now_sec - 30 * 86_400;
    if let Ok(walk) = repo
        .rev_walk([head_id])
        .sorting(gix::revision::walk::Sorting::ByCommitTime(
            gix::traverse::commit::simple::CommitTimeOrder::default(),
        ))
        .all()
    {
        for info in walk.flatten().take(25_000) {
            let Some(ts) = info.commit_time else {
                continue;
            };
            if ts < cutoff {
                break;
            }
            if let Ok(age_days) = usize::try_from((now_sec - ts).max(0) / 86_400)
                && age_days < 30
            {
                let bucket = 29 - age_days;
                sparkline[bucket] = sparkline[bucket].saturating_add(1);
            }
        }
    }
    if let Ok(mut g) = sparkline_cache().lock() {
        g.insert(
            cache_key.to_string(),
            (commit_sha.to_string(), today_bucket, sparkline.clone()),
        );
    }
    sparkline
}
