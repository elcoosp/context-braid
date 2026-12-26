//! Configuration hot reload (M14 T3, `docs/milestones/M14.md`): a poll-based
//! file watcher reloads the layered configuration when the user file changes
//! and applies it through the registry actor, broadcasting `config.changed`
//! to push subscribers. Polling (fingerprint of mtime + size) instead of an
//! inotify/FSEvents dependency keeps the watcher portable and bounded (one
//! stat per tick).
//!
//! A2 ("changing a setting from CLI, Raycast or app is reflected everywhere
//! within 200 ms"): CLI writes land in the user file and are picked up
//! within one poll tick; Raycast/app changes go through IPC, which persists
//! through the executor — the watcher then sees its own write, the reloaded
//! config equals the in-memory config and no churn event fires.

use crate::actors::daemon::RegistryHandle;
use crate::actors::supervisor::shutdown_signal;
use braid_model::config_v2::{RuntimeOverrides, load_layered_for_paths};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::watch;
use tracing::{debug, warn};

/// Default poll interval: a change is reflected well inside the 200 ms
/// budget of M14 A2.
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Fingerprint of the watched file: `None` when the file does not exist.
fn fingerprint(path: &std::path::Path) -> Option<(u64, u64, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|modified| {
            modified
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|duration| duration.as_nanos())
        })
        .map_or(0u64, |nanos| u64::try_from(nanos).unwrap_or(u64::MAX));
    Some((mtime, metadata.len(), u64::from(metadata.is_file())))
}

/// Runs the watcher loop until `shutdown` fires: every tick, reload the
/// layered configuration when the user file's fingerprint changed and apply
/// it through the registry (which deduplicates against the live config).
pub async fn config_watch_loop(
    path: PathBuf,
    registry: RegistryHandle,
    poll: Duration,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut last = fingerprint(&path);
    let mut ticker = tokio::time::interval(poll);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await; // first tick completes immediately
    loop {
        tokio::select! {
            () = shutdown_signal(&mut shutdown) => {
                debug!("config watcher draining on shutdown");
                return;
            }
            _ = ticker.tick() => {
                let current = fingerprint(&path);
                if current.is_none() || current == last {
                    continue;
                }
                last = current;
                reload_and_apply(&path, &registry).await;
            }
        }
    }
}

/// Reloads the layered configuration from `path` and hands the projection to
/// the registry actor. The registry applies it only when it differs from the
/// live config (self-write detection, T3).
async fn reload_and_apply(path: &std::path::Path, registry: &RegistryHandle) {
    let runtime = RuntimeOverrides::from_env();
    let report = match load_layered_for_paths(None, path, &runtime) {
        Ok(report) => report,
        Err(err) => {
            warn!("config reload failed: {err:#}");
            return;
        }
    };
    let runtime = RuntimeOverrides::from_env();
    let effective = report.effective_config(&runtime);
    let error_lines: Vec<String> = report
        .errors()
        .iter()
        .map(|error| format!("{} (line {:?})", error.message, error.line))
        .collect();
    for line in &error_lines {
        warn!("config file error (M14 A1 surface): {line}");
    }
    // M88 T2: the "work offline" setting publishes on every reload — a
    // `[forge].offline` flip from CLI/app lands within one poll tick.
    braid_git::set_forge_offline(effective.forge.offline);
    // M80 A2: the `[issue_links]` gate publishes the same way — the
    // connectors stay off (nothing dials out) until the user enables them.
    braid_git::set_issue_link_settings(&effective.issue_links);
    // M209 T3: the `[remote]` trust registry reloads the same way — a
    // `[remote].enabled` flip or a trusted-hosts edit lands within one poll
    // tick without restarting the ingress listener.
    let remote_policy: std::sync::Arc<dyn braid_model::remote_host::RemoteHostPolicy> =
        std::sync::Arc::new(braid_model::remote_host::RemoteHostRegistry::from_config(
            &effective.remote,
        ));
    if registry.apply_remote_hosts(remote_policy).await {
        debug!("[remote] trust policy reloaded from {}", path.display());
    }
    // M190 T3 (`docs/milestones/M190.md`): the `[matching]` opt-in
    // reloads the same way — an `embedding_signal` flip lands within one
    // poll tick without a restart; the index invalidates its cache on a
    // flip.
    if registry
        .apply_match_embedding_policy(effective.matching.embedding_signal)
        .await
    {
        debug!(
            "[matching] embedding opt-in reloaded from {}",
            path.display()
        );
    }
    // M156 A2 (`docs/milestones/M156.md`): "[storage] policy changes
    // take effect without restart" — the janitor subscribes to the
    // module policy watch; a `[storage]` edit (or a `[logs]` cap edit it
    // echoes) lands within one poll tick and the next pass runs with it.
    if crate::storage_janitor::publish_policy(&crate::storage_janitor::JanitorPolicy::from_config(
        &effective.storage,
        effective.logs.max_total_mb,
    )) {
        debug!("[storage] janitor policy reloaded from {}", path.display());
    }
    let config = effective.to_v1();
    if registry.apply_reloaded_config(config).await {
        debug!("config reloaded from {}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_POLL_INTERVAL, fingerprint};
    use std::fs;
    use std::time::Duration;

    #[test]
    fn fingerprint_tracks_mtime_and_size() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        assert!(fingerprint(&path).is_none(), "missing file: no fingerprint");
        fs::write(&path, "a = 1\n")?;
        let Some(first) = fingerprint(&path) else {
            anyhow::bail!("expected a fingerprint for an existing file");
        };
        assert!(first.2 == 1, "regular file");
        fs::write(&path, "a = 22\n")?;
        let Some(second) = fingerprint(&path) else {
            anyhow::bail!("expected a fingerprint for an existing file");
        };
        assert_ne!(first.1, second.1, "size changed");
        Ok(())
    }

    #[test]
    fn default_poll_is_within_the_200ms_budget() {
        assert!(DEFAULT_POLL_INTERVAL <= Duration::from_millis(200));
    }
}
