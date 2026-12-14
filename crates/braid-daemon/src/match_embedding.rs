//! The M190 embedding-signal daemon seam (`docs/milestones/M190.md`
//! T1/T3): the daemon-side twin of [`braid_model::match_embedding`].
//! It owns the `[matching].embedding_signal` opt-in (off by default,
//! A1), builds the per-repository vocabulary embeddings *incrementally*
//! from cheap local sources — the README head and the package manifests
//! the repositories already carry (T1: "Build per-repo vocabulary
//! embeddings incrementally") — and hands an immutable snapshot to the
//! dashboard assembly, which attaches it to the M69 scorer.
//!
//! The index is pure local file work: no network, no model download
//! (T3: "Strictly opt-in and local", INV-08). It never reads a wall
//! clock; the vocabulary refresh keys on the source files' `(mtime,
//! size)` fingerprint so unchanged repositories are not re-read between
//! assembly passes. When the opt-in is off, [`Self::snapshot_for`]
//! returns `None` without touching the filesystem — the engine scores
//! exactly like the M69 baseline (A1: "otherwise the feature stays
//! disabled by default").
//!
//! A `tracing::debug!` line records every rebuild at the observability
//! seam (the M15/M17 convention); a flipped opt-in invalidates the cache
//! so the next pass rebuilds against the new policy.

use braid_model::match_embedding::RepoEmbeddings;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The README byte budget folded per repository (the head carries the
/// topic vocabulary; bounding the read keeps an assembly pass bounded,
/// the INV-13 convention).
const README_HEAD_BYTES: u64 = 8 * 1024;

/// The manifest files whose package names feed the vocabulary (T1:
/// "README/package/commit vocabulary"). Commit subjects are folded by
/// the caller-supplied text refresh, not here (the assembly has the
/// paths, not the history) — the README + manifests carry the topical
/// vocabulary the corpus gate evaluates.
const VOCAB_FILES: &[&str] = &["README.md", "Cargo.toml", "package.json"];

/// One repository's cached vocabulary source state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct CachedRepo {
    /// Fingerprint of the vocabulary sources at fold time.
    fingerprint: u64,
    /// The folded vocabulary text (README head + package names).
    text: String,
}

#[derive(Debug, Default)]
struct IndexInner {
    enabled: bool,
    repos: BTreeMap<String, CachedRepo>,
    embeddings: Option<Arc<RepoEmbeddings>>,
}

/// The M190 vocabulary-embedding index (T1/T3). The daemon constructs
/// one per state, flips it from the `[matching]` config section at
/// startup and on every reload (the M209 apply convention), and the
/// dashboard assembly calls [`Self::snapshot_for`] per pass.
pub struct MatchEmbeddingIndex {
    inner: Mutex<IndexInner>,
}

impl Default for MatchEmbeddingIndex {
    /// A disabled index (the default posture, A1).
    fn default() -> Self {
        Self::new()
    }
}

impl MatchEmbeddingIndex {
    /// A disabled index (the default posture, A1).
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(IndexInner::default()),
        }
    }

    /// Sets the `[matching].embedding_signal` opt-in (T3). Flipping the
    /// flag invalidates the cached snapshot so the next pass rebuilds.
    pub fn set_enabled(&self, enabled: bool) {
        if let Ok(mut guard) = self.inner.lock()
            && guard.enabled != enabled
        {
            guard.enabled = enabled;
            guard.repos.clear();
            guard.embeddings = None;
        }
    }

    /// Whether the opt-in is currently on.
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.inner.lock().is_ok_and(|guard| guard.enabled)
    }

    /// The immutable embedding snapshot for the current repository set,
    /// or `None` when the opt-in is off (zero filesystem cost, A1).
    /// Unchanged repositories are not re-read (T1 incremental); removed
    /// repositories leave the map.
    #[must_use]
    pub fn snapshot_for(&self, repos: &[(String, PathBuf)]) -> Option<Arc<RepoEmbeddings>> {
        let mut guard = self.inner.lock().ok()?;
        if !guard.enabled {
            return None;
        }
        let mut changed = false;
        let mut fingerprints = BTreeMap::new();
        for (name, path) in repos {
            let fingerprint = source_fingerprint(path);
            fingerprints.insert(name.clone(), fingerprint);
            let stale = guard
                .repos
                .get(name)
                .is_none_or(|cached| cached.fingerprint != fingerprint);
            if stale {
                let text = fold_vocabulary(path);
                guard
                    .repos
                    .insert(name.clone(), CachedRepo { fingerprint, text });
                changed = true;
            }
        }
        // Repositories removed from the set leave the map (INV-13).
        let before = guard.repos.len();
        guard
            .repos
            .retain(|name, _| fingerprints.contains_key(name));
        if guard.repos.len() != before {
            changed = true;
        }
        if changed || guard.embeddings.is_none() {
            let mut embeddings = RepoEmbeddings::new();
            for (name, cached) in &guard.repos {
                embeddings.insert_repo_text(name, &cached.text);
            }
            embeddings.finalize();
            tracing::debug!(
                target: "braid::match_embedding",
                repos = embeddings.len(),
                "vocabulary embeddings rebuilt"
            );
            guard.embeddings = Some(Arc::new(embeddings));
        }
        guard.embeddings.clone()
    }
}

/// The `(mtime, size)` fingerprint over the repository's vocabulary
/// sources; missing files contribute zero. Deterministic per source
/// state.
fn source_fingerprint(repo: &Path) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for file in VOCAB_FILES {
        let path = repo.join(file);
        let (mtime, size) = std::fs::metadata(&path)
            .ok()
            .and_then(|meta| {
                let mtime = meta
                    .modified()
                    .ok()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_nanos();
                u64::try_from(mtime).ok().map(|mtime| (mtime, meta.len()))
            })
            .unwrap_or((0, 0));
        hash ^= mtime;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        hash ^= size;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Folds one repository's vocabulary text: the README head plus the
/// package names from the manifests (T1's "README/package …
/// vocabulary"). Missing files contribute nothing; every read is bounded
/// (the README head budget) and the manifests are scanned line-wise for
/// the `name` field only — untrusted content is data, never instructions
/// (INV-11/INV-12).
fn fold_vocabulary(repo: &Path) -> String {
    let mut text = String::new();
    let readme = repo.join("README.md");
    if let Ok(head) = std::fs::File::open(&readme) {
        use std::io::Read as _;
        let mut limited = head.take(README_HEAD_BYTES);
        // best-effort read: unreadable or oversized input degrades to empty text (M29 rationale)
        let _ = limited.read_to_string(&mut text);
        text.push(' ');
    }
    for file in ["Cargo.toml", "package.json"] {
        let path = repo.join(file);
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in content.lines() {
            let trimmed = line.trim();
            // `name = "x"` (Cargo.toml) or `"name": "x",` (package.json).
            let keyless = trimmed.trim_start_matches('"');
            let name_value = if keyless.starts_with("name") {
                keyless
                    .split_once('=')
                    .map(|(_, value)| value)
                    .or_else(|| keyless.split_once(':').map(|(_, value)| value))
            } else {
                None
            };
            if let Some(value) = name_value {
                let value = value
                    .trim()
                    .trim_matches(['"', '\'', ','])
                    .trim()
                    .to_string();
                if !value.is_empty() && value.len() <= 128 {
                    text.push_str(&value);
                    text.push(' ');
                }
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_repo(dir: &Path, readme: &str, cargo_name: &str) {
        std::fs::create_dir_all(dir).expect("mkdir");
        std::fs::write(dir.join("README.md"), readme).expect("write README");
        std::fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname = \"{cargo_name}\"\n"),
        )
        .expect("write Cargo.toml");
    }

    fn repos_in(dir: &Path, names: &[&str]) -> Vec<(String, PathBuf)> {
        names
            .iter()
            .map(|name| ((*name).to_string(), dir.join(name)))
            .collect()
    }

    #[test]
    fn a1_disabled_snapshot_costs_nothing() {
        // A1: "otherwise the feature stays disabled by default" — the
        // disabled index returns None and never touches the filesystem.
        let index = MatchEmbeddingIndex::new();
        let missing = repos_in(Path::new("/nonexistent-braid-m190"), &["repo-a"]);
        assert!(index.snapshot_for(&missing).is_none());
        assert!(!index.enabled());
    }

    #[test]
    fn t1_enabled_index_folds_readme_and_package_vocabulary() {
        // T1: the embeddings fold the README/package vocabulary; the
        // topical evidence simulates against the folded repo.
        let dir = tempfile::tempdir().expect("tmp");
        write_repo(
            &dir.path().join("invoices"),
            "invoice billing ledger payments reconciliation",
            "braid-invoices",
        );
        let index = MatchEmbeddingIndex::new();
        index.set_enabled(true);
        let repos = repos_in(dir.path(), &["invoices"]);
        let snapshot = index.snapshot_for(&repos).expect("enabled snapshot");
        let hit = snapshot
            .similarity("invoices", "reconcile customer payments statements")
            .expect("topical overlap from the folded vocabulary");
        assert!(hit.score >= braid_model::match_embedding::EMBEDDING_FLOOR);
    }

    #[test]
    fn t1_unchanged_repositories_are_not_re_read() {
        // T1: "incrementally" — the second pass reuses the cached fold;
        // a changed README re-folds exactly that repository.
        let dir = tempfile::tempdir().expect("tmp");
        let repo = dir.path().join("invoices");
        write_repo(&repo, "invoice billing ledger payments", "braid-invoices");
        let index = MatchEmbeddingIndex::new();
        index.set_enabled(true);
        let repos = repos_in(dir.path(), &["invoices"]);
        let first = index.snapshot_for(&repos).expect("first snapshot");
        let second = index.snapshot_for(&repos).expect("second snapshot");
        assert_eq!(first, second, "unchanged sources: identical snapshot");
        std::fs::write(repo.join("README.md"), "hiking trails elevation waypoints")
            .expect("rewrite README");
        let third = index.snapshot_for(&repos).expect("third snapshot");
        assert!(
            third
                .similarity("invoices", "hiking elevation waypoints")
                .is_some(),
            "the refreshed vocabulary re-folds the changed repository"
        );
    }

    #[test]
    fn t3_opt_in_flip_invalidates_the_cache() {
        // T3: a flip off clears the snapshot; flipping back rebuilds.
        let dir = tempfile::tempdir().expect("tmp");
        write_repo(&dir.path().join("invoices"), "invoice billing ledger", "x");
        let index = MatchEmbeddingIndex::new();
        index.set_enabled(true);
        let repos = repos_in(dir.path(), &["invoices"]);
        assert!(index.snapshot_for(&repos).is_some());
        index.set_enabled(false);
        assert!(index.snapshot_for(&repos).is_none());
        index.set_enabled(true);
        assert!(index.snapshot_for(&repos).is_some());
    }

    #[test]
    fn inv13_removed_repositories_leave_the_map() {
        // INV-13: a repository removed from the set stops contributing.
        let dir = tempfile::tempdir().expect("tmp");
        write_repo(&dir.path().join("invoices"), "invoice billing ledger", "x");
        write_repo(
            &dir.path().join("trailmaps"),
            "hiking trails elevation",
            "y",
        );
        let index = MatchEmbeddingIndex::new();
        index.set_enabled(true);
        let both = repos_in(dir.path(), &["invoices", "trailmaps"]);
        let snapshot = index.snapshot_for(&both).expect("both");
        assert_eq!(snapshot.len(), 2);
        let one = repos_in(dir.path(), &["invoices"]);
        let snapshot = index.snapshot_for(&one).expect("one");
        assert_eq!(snapshot.len(), 1);
    }
}
