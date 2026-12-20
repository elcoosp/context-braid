//! The artifact service (M131 T2/T3/T4, `docs/milestones/M131.md`): the
//! CAS blob store + the SQLite metadata mirror behind the
//! `artifact.list/get/open/reveal/discard/export` API surface and its
//! `artifact.*` events.
//!
//! - **T2** — ingestion is hash-deduped ([`crate::cas::CasStore`]), quota
//!   checked *before* any byte lands ([`ArtifactService::quota`]),
//!   atomically staged, and verified on read; the retention hook
//!   ([`ArtifactService::prune`]) removes discarded rows past the horizon
//!   together with their blobs.
//! - **T3** — every user-visible verb lands an `artifact.*` event in the
//!   store's bounded event log (the `M12` seam); `open`/`reveal` ride the
//!   [`PathOpener`] platform seam (INV-01: spawn, never wait — the CLI
//!   process is short-lived, the daemon calls it off the state lock).
//! - **T4** — [`ArtifactService::ingest_directory`] is the backwards-
//!   compatibility path: existing archive files ingest **only** when the
//!   user points the CLI at them (nothing scans on its own).
//! - **A1/A2/A3** — one content hash is one blob; artifacts are traceable
//!   to `(session, repo)` or explicitly unassigned; the property suite
//!   (`tests/artifacts_properties.rs`) pins no-orphan-blobs/no-leaks.

use crate::cas::{CasEntry, CasError, CasStore};
use crate::inspection::ArchiveInspector;
use crate::store::{
    BraidStore, StoredArtifact, StoredArtifactApply, StoredArtifactReview, StoredLedgerEntry,
};
use anyhow::{Context, Result};
use braid_model::artifact::{
    Artifact, ArtifactKind, ArtifactOrigin, ArtifactState, compose_artifact_id,
};

/// The metadata row for one document (the store keeps the filter columns
/// plus the serialized document — the M71/M72 seam shape).
#[must_use]
pub fn to_row(document: &Artifact, now_ms: u64) -> StoredArtifact {
    StoredArtifact {
        id: document.id.clone(),
        sha256: document.sha256.clone(),
        size: document.size,
        name: document.name.clone(),
        kind: document.kind.as_str().to_string(),
        state: document.state.as_str().to_string(),
        repo: document.location.repo.clone(),
        session_id: document.source.session.clone(),
        document: serde_json::to_string(document).unwrap_or_default(),
        created_ms: document.created_at_ms,
        updated_ms: now_ms,
    }
}

/// Parses one row back onto its document (a corrupt document — an older
/// daemon — is an error, never guessed).
///
/// # Errors
///
/// [`anyhow::Error`] when the stored document is not valid JSON.
pub fn from_row(row: &StoredArtifact) -> Result<Artifact> {
    serde_json::from_str(&row.document)
        .with_context(|| format!("parsing artifact document {}", row.id))
}
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The ingest guard (INV-13): a single artifact larger than this is
/// refused before any byte is staged.
pub const MAX_INGEST_BYTES: u64 = 1024 * 1024 * 1024;

/// The bulk-ingest file cap (T4): one user action ingests at most this
/// many archives.
pub const MAX_BULK_FILES: usize = 500;

/// The event-log kinds the service records (T3 "+ events").
pub const EVENT_INGESTED: &str = "artifact.ingested";
pub const EVENT_EXPORTED: &str = "artifact.exported";
pub const EVENT_DISCARDED: &str = "artifact.discarded";
pub const EVENT_OPENED: &str = "artifact.opened";
pub const EVENT_REVEALED: &str = "artifact.revealed";
pub const EVENT_PRUNED: &str = "artifact.pruned";
pub const EVENT_APPLIED: &str = "artifact.applied";
/// M142 T2 (`docs/milestones/M142.md`): the review loop settled — the
/// subject carries the artifact id and the verdict.
pub const EVENT_REVIEWED: &str = "artifact.reviewed";
/// M143 T1 (`docs/milestones/M143.md`): the artifact published — the
/// subject carries the artifact id and the PR URL.
pub const EVENT_PUBLISHED: &str = "artifact.published";

/// The log cap the review record enforces at the service seam (INV-13:
/// the loop already caps its log; the store seam re-checks so no caller
/// can smuggle an unbounded log in).
pub const REVIEW_LOG_MAX_BYTES: usize = 64 * 1024;

/// The desktop seam behind `open`/`reveal` (T3): the blob path is handed
/// to the platform shell; implementors must spawn and return (INV-01),
/// never block on the child.
pub trait PathOpener: Send + Sync {
    /// Opens the path with the platform's default handler.
    ///
    /// # Errors
    ///
    /// When the platform handler cannot be spawned.
    fn open(&self, path: &Path) -> Result<()>;

    /// Reveals the path in the platform's file manager.
    ///
    /// # Errors
    ///
    /// When the platform handler cannot be spawned.
    fn reveal(&self, path: &Path) -> Result<()>;
}

/// The production opener: fire-and-forget spawn of the platform's default
/// handler (`open` on macOS, `xdg-open` elsewhere; `--reveal`/select for
/// reveal). The child is left running — the caller never waits (INV-01).
pub struct DesktopOpener;

impl PathOpener for DesktopOpener {
    fn open(&self, path: &Path) -> Result<()> {
        let program = opener_program();
        std::process::Command::new(program)
            .arg(path)
            .spawn()
            .with_context(|| format!("spawning {program} for {}", path.display()))?;
        Ok(())
    }

    fn reveal(&self, path: &Path) -> Result<()> {
        let program = opener_program();
        let mut command = std::process::Command::new(program);
        match program {
            "open" => {
                command.arg("-R").arg(path); // Finder reveal
            }
            "explorer.exe" => {
                command.arg("/select,".to_owned() + path.to_string_lossy().as_ref());
            }
            _ => {
                // xdg-open cannot select: reveal its parent directory.
                if let Some(parent) = path.parent() {
                    command.arg(parent);
                } else {
                    command.arg(path);
                }
            }
        }
        command
            .spawn()
            .with_context(|| format!("spawning {program} to reveal {}", path.display()))?;
        Ok(())
    }
}

/// The platform's default-handler program.
fn opener_program() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer.exe"
    } else {
        "xdg-open"
    }
}

/// A recording opener for tests and dry runs (the seam receives the path,
/// nothing spawns).
pub struct NoopOpener;

impl PathOpener for NoopOpener {
    fn open(&self, _path: &Path) -> Result<()> {
        Ok(())
    }

    fn reveal(&self, _path: &Path) -> Result<()> {
        Ok(())
    }
}

/// A test double that records every path it receives.
pub struct RecordingOpener {
    actions: Mutex<Vec<PathBuf>>,
}

impl RecordingOpener {
    /// An empty recorder.
    #[must_use]
    pub fn new() -> Self {
        Self {
            actions: Mutex::new(Vec::new()),
        }
    }

    /// The recorded paths in call order.
    #[must_use]
    pub fn actions(&self) -> Vec<PathBuf> {
        // A poisoned recorder lock loses the test evidence — never the data.
        self.actions
            .lock()
            .map_or_else(|_| Vec::new(), |actions| actions.clone())
    }
}

impl Default for RecordingOpener {
    fn default() -> Self {
        Self::new()
    }
}

impl PathOpener for RecordingOpener {
    fn open(&self, path: &Path) -> Result<()> {
        if let Ok(mut actions) = self.actions.lock() {
            actions.push(path.to_path_buf());
        }
        Ok(())
    }

    fn reveal(&self, path: &Path) -> Result<()> {
        if let Ok(mut actions) = self.actions.lock() {
            actions.push(path.to_path_buf());
        }
        Ok(())
    }
}

/// One ingestion request (T2): the caller supplies everything it knows;
/// unknown halves stay `None` (A2: unassigned is explicit).
#[derive(Debug, Clone)]
pub struct IngestRequest {
    /// The capture name (file name).
    pub name: String,
    /// What the artifact is.
    pub kind: ArtifactKind,
    /// The content bytes (hashed into the CAS).
    pub bytes: Vec<u8>,
    /// The owning session (M72 id), when attributed.
    pub session: Option<String>,
    /// The reporting platform id.
    pub platform: String,
    /// The source URL (browser captures).
    pub url: Option<String>,
    /// The repository the artifact belongs to, when known.
    pub repo: Option<String>,
    /// The worktree the artifact belongs to (apply steps, M140).
    pub worktree: Option<String>,
    /// How the artifact entered the store.
    pub origin: ArtifactOrigin,
}

/// One prune report (T2 retention evidence).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// Rows removed (discarded past the horizon).
    pub rows_removed: usize,
    /// CAS blobs removed with them.
    pub blobs_removed: usize,
}

/// The ingested artifact view: the stored row plus the dedupe outcome.
#[derive(Debug, Clone)]
pub struct IngestedArtifact {
    /// The artifact id (`art-<sha12>-<slug>`).
    pub id: String,
    /// The content hash (the blob name).
    pub sha256: String,
    /// The full metadata document.
    pub document: Artifact,
    /// The CAS dedupe outcome (T2/A1 evidence).
    pub deduped: CasEntry,
}

/// The artifact service (T2/T3/T4): CAS bytes + SQLite metadata + events.
pub struct ArtifactService {
    cas: CasStore,
    pub(crate) store: Arc<Mutex<Box<dyn BraidStore>>>,
    /// The optional total-bytes budget (T2 quota hook); `None` = unlimited.
    quota: Option<u64>,
    opener: Arc<dyn PathOpener>,
}

impl ArtifactService {
    /// The default CAS root (T1):
    /// `<run dir>/artifacts/cas` — on macOS
    /// `~/Library/Application Support/ContextBraid/artifacts/cas`.
    #[must_use]
    pub fn default_root() -> PathBuf {
        braid_model::default_run_dir().join("artifacts").join("cas")
    }

    /// Builds the service over `cas_root` and any [`BraidStore`].
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the CAS root cannot be created.
    pub fn new(
        cas_root: &Path,
        store: Arc<Mutex<Box<dyn BraidStore>>>,
        quota: Option<u64>,
        opener: Arc<dyn PathOpener>,
    ) -> Result<Self> {
        Ok(Self {
            cas: CasStore::open(cas_root)?,
            store,
            quota,
            opener,
        })
    }

    /// The CAS store (tests and the `braid db`-style introspection).
    #[must_use]
    pub fn cas(&self) -> &CasStore {
        &self.cas
    }

    /// The metadata store (tests assert the events through it).
    #[must_use]
    pub fn store(&self) -> Arc<Mutex<Box<dyn BraidStore>>> {
        Arc::clone(&self.store)
    }

    /// Ingests one artifact (T2): quota → CAS ingest → metadata upsert →
    /// event. Idempotent on `(sha256, name)` (INV-14): the second ingest
    /// of the same capture reuses the id and the blob.
    ///
    /// # Errors
    ///
    /// [`CasError::QuotaExceeded`] when the budget would be exceeded;
    /// [`anyhow::Error`] for storage failures.
    pub fn ingest(&self, request: &IngestRequest) -> Result<IngestedArtifact> {
        let size = u64::try_from(request.bytes.len()).unwrap_or(u64::MAX);
        // INV-13: refuse absurd payloads before any byte is staged.
        if size > MAX_INGEST_BYTES {
            return Err(CasError::QuotaExceeded {
                max_bytes: MAX_INGEST_BYTES,
                needed: size,
            }
            .into());
        }
        // T2 quota hook: the whole store must stay within budget.
        if let Some(max_bytes) = self.quota {
            let needed = self.cas.usage()?.saturating_add(size);
            if needed > max_bytes {
                return Err(CasError::QuotaExceeded { max_bytes, needed }.into());
            }
        }
        let deduped = self.cas.ingest(&request.bytes)?;
        let now = now_ms();
        let id = compose_artifact_id(&deduped.sha256, &request.name);
        // Upsert keeps the first created stamp and never resets a state
        // the user moved forward (INV-14: retries never regress).
        let existing = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?
            .artifact(&id)?;
        // M134 (`docs/milestones/M134.md`): archive ingests run the
        // bounded inspection and fill the safety report; the lifecycle
        // moves to `inspected` unless the user already moved it further
        // (INV-14: retries never regress). Non-archive kinds keep the
        // `pending` report until their own analyzers exist (M140/M141).
        let mut state = existing.as_ref().map_or(ArtifactState::Received, |row| {
            ArtifactState::parse(&row.state).unwrap_or(ArtifactState::Received)
        });
        let safety_report = if request.kind == braid_model::artifact::ArtifactKind::Archive {
            let report = crate::inspection::ZipInspector::new(
                crate::inspection::InspectionLimits::default(),
            )
            .inspect(Box::new(std::io::Cursor::new(request.bytes.as_slice())));
            if state == ArtifactState::Received {
                state = ArtifactState::Inspected;
            }
            report.map_or_else(
                |error| braid_model::artifact::SafetyReport {
                    verdict: braid_model::artifact::SafetyVerdict::Blocked,
                    notes: format!("unparseable archive, rejected: {error}"),
                },
                |report| report.to_model_report(),
            )
        } else {
            braid_model::artifact::SafetyReport::default()
        };
        let mut document = Artifact {
            id: id.clone(),
            kind: request.kind,
            sha256: deduped.sha256.clone(),
            size: deduped.size,
            name: request.name.clone(),
            source: braid_model::artifact::ArtifactSource {
                session: request.session.clone(),
                platform: request.platform.clone(),
                url: request.url.clone(),
            },
            location: braid_model::artifact::ArtifactLocation {
                repo: request.repo.clone(),
                worktree: request.worktree.clone(),
            },
            created_at_ms: existing.as_ref().map_or(now, |row| row.created_ms),
            state,
            safety_report,
            provenance: braid_model::artifact::Provenance {
                origin: request.origin,
                captured_at_ms: existing.as_ref().map_or(now, |row| row.created_ms),
                detail: None,
            },
        };
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        // Re-read under the write lock: a concurrent discard/transition (or
        // prune) between the first read and this upsert must not regress —
        // INV-14 ("retries never regress"). The more advanced of the two
        // states wins; a blob pruned in that window is re-staged before the
        // row lands (the A3 no-dangling-reference invariant).
        if let Ok(Some(concurrent)) = store.artifact(&id) {
            let concurrent_state =
                ArtifactState::parse(&concurrent.state).unwrap_or(ArtifactState::Received);
            if state_rank(concurrent_state) > state_rank(state) {
                state = concurrent_state;
            }
            if concurrent.created_ms < document.created_at_ms {
                document.created_at_ms = concurrent.created_ms;
                document.provenance.captured_at_ms = concurrent.created_ms;
            }
            if !self.cas.has(&deduped.sha256) {
                self.cas.ingest(&request.bytes)?;
            }
        }
        // The merged state (and stamp) flow into the document before the
        // row is built — the row column and the document JSON must agree.
        document.state = state;
        let row = to_row(&document, now);
        store.record_artifact(&row)?;
        store.record_event(EVENT_INGESTED, &format!("{id} {}", request.name), now)?;
        let sha256 = deduped.sha256.clone();
        Ok(IngestedArtifact {
            id,
            sha256,
            document,
            deduped,
        })
    }

    /// Reads one artifact document (T3 `get`).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store or the document fails.
    pub fn get(&self, id: &str) -> Result<Option<Artifact>> {
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?
            .artifact(id)?
            .map(|row| from_row(&row))
            .transpose()
    }

    /// Lists artifacts, newest first (T3 `list`).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn list(&self, limit: usize) -> Result<Vec<Artifact>> {
        let rows = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?
            .list_artifacts(limit)?;
        rows.iter().map(from_row).collect::<Result<Vec<_>>>()
    }

    /// Reads and verifies the blob behind one artifact (A1's read path).
    ///
    /// # Errors
    ///
    /// [`CasError::Corruption`] on a hash mismatch; [`anyhow::Error`] for
    /// storage failures.
    pub fn read_blob(&self, id: &str) -> Result<Vec<u8>> {
        let artifact = self
            .get(id)?
            .ok_or_else(|| anyhow::anyhow!("artifact {id} is not recorded"))?;
        self.cas.read(&artifact.sha256)
    }

    /// Exports one artifact to `dest` under its capture name (T3
    /// `export`): the write is atomic (`.part` + rename, the INV-06
    /// download convention).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the artifact is missing or the destination
    /// cannot be written.
    pub fn export(&self, id: &str, dest: &Path) -> Result<PathBuf> {
        let artifact = self
            .get(id)?
            .ok_or_else(|| anyhow::anyhow!("artifact {id} is not recorded"))?;
        let bytes = self.read_blob(id)?;
        std::fs::create_dir_all(dest)?;
        let target = dest.join(sanitize_name(&artifact.name));
        let part = dest.join(format!(
            "{}.part-{}",
            sanitize_name(&artifact.name),
            std::process::id()
        ));
        let staged: Result<()> = (|| {
            use std::io::Write as _;
            let mut file = std::fs::File::create(&part)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(error) = staged {
            // best-effort cleanup of the staged .part; retention sweeps any leftover (M29 T2)
            let _ = std::fs::remove_file(&part);
            return Err(error);
        }
        if let Err(error) = std::fs::rename(&part, &target) {
            // best-effort cleanup of the staged .part; retention sweeps any leftover (M29 T2)
            let _ = std::fs::remove_file(&part);
            return Err(error.into());
        }
        let now = now_ms();
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?
            .record_event(EVENT_EXPORTED, &format!("{id} {}", target.display()), now)?;
        Ok(target)
    }

    /// Marks one artifact discarded (T3 `discard`); the row and blob stay
    /// until retention prunes them (INV-12: reversible). The serialized
    /// document and the row's state column move together — they must
    /// never diverge.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn discard(&self, id: &str, at_ms: u64) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        let existing = store.artifact(id)?;
        let Some(row) = existing else {
            return Ok(false);
        };
        let mut document = from_row(&row)?;
        document.state = ArtifactState::Discarded;
        store.record_artifact(&to_row(&document, at_ms))?;
        store.set_artifact_state(id, ArtifactState::Discarded.as_str(), at_ms)?;
        store.record_event(EVENT_DISCARDED, id, at_ms)?;
        Ok(true)
    }

    /// Records one apply (M140 T3, `docs/milestones/M140.md`): the
    /// document's state moves to [`ArtifactState::Applied`] with the
    /// worktree location stamped, the durable
    /// artifact ↔ worktree ↔ branch row upserts, and the `artifact.applied`
    /// event lands — the three writes the cockpit/CLI renders the applied
    /// state from. Re-invocation for the same artifact (T3 idempotent
    /// re-apply) advances the same mapping row and re-stamps the document
    /// (INV-14: no duplicate side effects).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the artifact is not recorded or the store
    /// fails.
    pub fn mark_applied(&self, apply: &StoredArtifactApply) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        let existing = store.artifact(&apply.artifact_id)?;
        let Some(row) = existing else {
            return Ok(false);
        };
        let mut document = from_row(&row)?;
        document.state = ArtifactState::Applied;
        document.location.worktree = Some(apply.worktree.clone());
        store.record_artifact(&to_row(&document, apply.applied_ms))?;
        store.set_artifact_state(
            &apply.artifact_id,
            ArtifactState::Applied.as_str(),
            apply.applied_ms,
        )?;
        store.record_artifact_apply(apply)?;
        store.record_event(
            EVENT_APPLIED,
            &format!("{} {}", apply.artifact_id, apply.branch),
            apply.applied_ms,
        )?;
        // M144 T1: the audit trail records the operation itself — the
        // branch, the commits, the worktree; never file contents (A2).
        store.record_ledger_entry(&StoredLedgerEntry {
            artifact_id: apply.artifact_id.clone(),
            operation: "apply".to_string(),
            detail: format!("{} ({})", apply.branch, apply.mode),
            base_sha: apply.base_sha.clone(),
            result_sha: apply.head_sha.clone(),
            worktree: apply.worktree.clone(),
            at_ms: apply.applied_ms,
        })?;
        Ok(true)
    }

    /// Reads one artifact's apply mapping (M140 T3); `None` until the
    /// artifact is applied.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn apply_record(&self, id: &str) -> Result<Option<StoredArtifactApply>> {
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?
            .artifact_apply(id)
    }

    /// Records one review (M142 T2/T3, `docs/milestones/M142.md`): the
    /// loop's verdict becomes the artifact's current review status, the
    /// bounded log is re-capped at this seam (INV-13), and the
    /// `artifact.reviewed` event lands. Re-invocation for the same
    /// artifact advances the same row (INV-14). Returns `false` when the
    /// artifact is not recorded (honest absence, INV-15).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn mark_reviewed(&self, review: &StoredArtifactReview) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        let existing = store.artifact(&review.artifact_id)?;
        if existing.is_none() {
            return Ok(false);
        }
        let mut bounded = review.clone();
        if bounded.log.len() > REVIEW_LOG_MAX_BYTES {
            bounded.log = truncate_log(&bounded.log, REVIEW_LOG_MAX_BYTES);
        }
        store.record_artifact_review(&bounded)?;
        store.record_event(
            EVENT_REVIEWED,
            &format!("{} {}", bounded.artifact_id, bounded.status),
            bounded.reviewed_ms,
        )?;
        // M144 T1: the verdict is an audit fact; the log is not (A2).
        store.record_ledger_entry(&StoredLedgerEntry {
            artifact_id: bounded.artifact_id.clone(),
            operation: "review".to_string(),
            detail: bounded.status.clone(),
            base_sha: String::new(),
            result_sha: String::new(),
            worktree: String::new(),
            at_ms: bounded.reviewed_ms,
        })?;
        Ok(true)
    }

    /// Records one publish (M143 T1, `docs/milestones/M143.md`): the
    /// `artifact.published` event lands with the PR URL — the durable
    /// provenance trail (ids and links only; file contents never enter
    /// the event log). Returns `false` when the artifact is not recorded.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn mark_published(&self, id: &str, pr_url: &str, commit_sha: &str) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        let existing = store.artifact(id)?;
        if existing.is_none() {
            return Ok(false);
        }
        store.record_event(
            EVENT_PUBLISHED,
            &format!("{id} {pr_url} {commit_sha}"),
            now_ms(),
        )?;
        // M144 T1: the publish is an audit fact — the PR url and the
        // pushed sha (A2: ids and links only).
        let now = now_ms();
        store.record_ledger_entry(&StoredLedgerEntry {
            artifact_id: id.to_string(),
            operation: "publish".to_string(),
            detail: pr_url.to_string(),
            base_sha: String::new(),
            result_sha: commit_sha.to_string(),
            worktree: String::new(),
            at_ms: now,
        })?;
        Ok(true)
    }

    /// Reads one artifact's latest review (M142 T2); `None` until the
    /// artifact was reviewed.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn review_record(&self, id: &str) -> Result<Option<StoredArtifactReview>> {
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?
            .artifact_review(id)
    }

    /// Records one undo (M144 T1, `docs/milestones/M144.md`): the
    /// revert lands as the ledger's `undo` entry — the audited inverse
    /// of the apply. Returns `false` when the artifact is not recorded.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn mark_undone(&self, id: &str, branch: &str, base_sha: &str) -> Result<bool> {
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        let existing = store.artifact(id)?;
        if existing.is_none() {
            return Ok(false);
        }
        let now = now_ms();
        store.record_ledger_entry(&StoredLedgerEntry {
            artifact_id: id.to_string(),
            operation: "undo".to_string(),
            detail: branch.to_string(),
            base_sha: base_sha.to_string(),
            result_sha: String::new(),
            worktree: String::new(),
            at_ms: now,
        })?;
        store.record_event("artifact.undone", &format!("{id} {branch}"), now)?;
        Ok(true)
    }

    /// Reads the newest ledger entries (M144 T2: the aggregation view's
    /// source — artifacts → operations), newest first, bounded by
    /// `limit` (INV-13).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn ledger(&self, limit: usize) -> Result<Vec<StoredLedgerEntry>> {
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?
            .ledger_entries(limit)
    }

    /// Prunes ledger entries past the retention horizon (M144 T3);
    /// destructive, so the caller carries the confirmation (INV-12).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store fails.
    pub fn prune_ledger(&self, older_than_ms: u64, now_ms: u64) -> Result<usize> {
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?
            .prune_ledger(older_than_ms, now_ms)
    }

    /// Opens one artifact with the platform handler (T3 `open`, INV-01:
    /// spawn, never wait).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the artifact or the platform spawn fails.
    pub fn open(&self, id: &str) -> Result<()> {
        let artifact = self
            .get(id)?
            .ok_or_else(|| anyhow::anyhow!("artifact {id} is not recorded"))?;
        let path = self.cas.blob_path(&artifact.sha256)?;
        self.opener.open(&path)?;
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?
            .record_event(EVENT_OPENED, id, now_ms())?;
        Ok(())
    }

    /// Reveals one artifact in the platform file manager (T3 `reveal`).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the artifact or the platform spawn fails.
    pub fn reveal(&self, id: &str) -> Result<()> {
        let artifact = self
            .get(id)?
            .ok_or_else(|| anyhow::anyhow!("artifact {id} is not recorded"))?;
        let path = self.cas.blob_path(&artifact.sha256)?;
        self.opener.reveal(&path)?;
        self.store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?
            .record_event(EVENT_REVEALED, id, now_ms())?;
        Ok(())
    }

    /// The retention hook (T2): removes discarded rows whose discard stamp
    /// is older than `now_ms - older_than_ms` together with their blobs.
    /// Blobs only die when no surviving row references them (two captures
    /// of one content share a blob legally) — the A3 no-orphan invariant.
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the store or the CAS fails.
    pub fn prune(&self, older_than_ms: u64, now_ms: u64) -> Result<PruneReport> {
        let store = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("store lock poisoned"))?;
        // The prune's semantics need the whole row set: the stale discarded
        // rows are the *oldest* rows (outside any newest-first window), and
        // the A3 no-orphan invariant needs the referenced-sha set across
        // every surviving row — not just the newest page. Page with a
        // doubling limit until a short page returns.
        let mut rows;
        let mut page_limit: usize = 1_000;
        loop {
            let page = store.list_artifacts(page_limit)?;
            let page_full = page.len() == page_limit;
            rows = page;
            if !page_full || page_limit > usize::MAX / 2 {
                break;
            }
            page_limit = page_limit.saturating_mul(2);
        }
        let horizon = now_ms.saturating_sub(older_than_ms);
        let mut report = PruneReport::default();
        let mut deleted_ids: Vec<String> = Vec::new();
        for row in &rows {
            let discarded = row.state == ArtifactState::Discarded.as_str();
            let stale = row.updated_ms < horizon;
            if discarded && stale && store.delete_artifact(&row.id)? {
                report.rows_removed += 1;
                deleted_ids.push(row.id.clone());
            }
        }
        let remaining_shas: std::collections::BTreeSet<&str> = rows
            .iter()
            .filter(|row| !deleted_ids.contains(&row.id))
            .map(|row| row.sha256.as_str())
            .collect();
        for id in &deleted_ids {
            let sha = rows
                .iter()
                .find(|row| &row.id == id)
                .map(|row| row.sha256.clone());
            if let Some(sha) = sha
                && !remaining_shas.contains(sha.as_str())
                && self.cas.remove(&sha)?
            {
                report.blobs_removed += 1;
            }
        }
        store.record_event(
            EVENT_PRUNED,
            &format!(
                "rows={} blobs={}",
                report.rows_removed, report.blobs_removed
            ),
            now_ms,
        )?;
        Ok(report)
    }

    /// **T4** — ingests every archive file in `dir` (the backwards-
    /// compatibility path for existing Downloads ZIPs). Runs **only** when
    /// the user points the CLI at the directory; files already ingested
    /// dedupe (INV-14).
    ///
    /// # Errors
    ///
    /// [`anyhow::Error`] when the directory cannot be read; individual
    /// file failures are returned in `results`, not fatal.
    pub fn ingest_directory(
        &self,
        dir: &Path,
        repo: Option<&str>,
        kind: ArtifactKind,
    ) -> Result<Vec<Result<IngestedArtifact>>> {
        let mut results = Vec::new();
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && is_archive_name(&path.to_string_lossy()))
            .collect();
        // Sort the full list before truncating: the cap must select a
        // deterministic set, not readdir order.
        entries.sort();
        entries.truncate(MAX_BULK_FILES);
        for path in entries {
            let name = path.file_name().map_or_else(
                || "archive.zip".to_string(),
                |name| name.to_string_lossy().into_owned(),
            );
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(err) => {
                    results.push(Err(anyhow::anyhow!("{}: {err}", path.display())));
                    continue;
                }
            };
            results.push(self.ingest(&IngestRequest {
                name,
                kind,
                bytes,
                session: None,
                platform: "cli-ingest".to_string(),
                url: None,
                repo: repo.map(String::from),
                worktree: None,
                origin: ArtifactOrigin::CliIngest,
            }));
        }
        Ok(results)
    }
}

/// Whether a file name looks like an archive (T4: `.zip` today — the
/// Drop Inbox's artifact shape).
fn is_archive_name(name: &str) -> bool {
    name.to_lowercase().ends_with(".zip")
}

/// The lifecycle rank used to merge concurrent state transitions: the more
/// advanced state wins so a retry never regresses the user's move (INV-14).
fn state_rank(state: ArtifactState) -> u8 {
    match state {
        ArtifactState::Received => 0,
        ArtifactState::Inspected => 1,
        ArtifactState::Applied => 2,
        ArtifactState::Discarded => 3,
    }
}

/// The capture name sanitized for export paths (INV-11: the name is
/// untrusted data — no separators, no traversal, bounded).
fn sanitize_name(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("artifact.zip")
        .to_string();
    let cleaned: String = base
        .chars()
        .filter(|ch| !matches!(ch, '/' | '\\' | '\0'))
        .take(128)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "artifact.zip".to_string()
    } else {
        cleaned
    }
}

/// The epoch-ms now (the service's single clock read per verb; public so
/// the CLI's discard/prune verbs stamp the same clock).
#[must_use]
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
        .try_into()
        .unwrap_or(u64::MAX)
}

/// Truncates a log at a line boundary keeping the tail (INV-13; the
/// failure summary lives at the end of output). Mirrors the apply
/// pipeline's preview truncation.
fn truncate_log(log: &str, max_bytes: usize) -> String {
    if log.len() <= max_bytes {
        return log.to_string();
    }
    let mut cut = log.len() - max_bytes;
    while !log.is_char_boundary(cut) {
        cut -= 1;
    }
    if let Some(pos) = log[cut..].find('\n') {
        cut += pos + 1;
    }
    format!("(log truncated)\n{}", &log[cut..])
}
