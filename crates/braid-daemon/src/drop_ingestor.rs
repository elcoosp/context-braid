//! The Drop Inbox ingestor (M135 T1/T2/T3, `docs/milestones/M135.md`):
//! one conditional list per poll window over the configured
//! [`DropTransport`], every landing through the one `DownloadManager`
//! pipeline, the artifact-store sink (T3) and the INV-06 consume. Split
//! out of `drop_inbox.rs` (the source-file budget keeps this seam its own
//! file; the config/migration/sanitize half stays there).

use crate::download::{DownloadManager, DownloadRequest, HttpSource, HttpTransfer};
use crate::drop_inbox::{drop_pre_rename_check, infer_repo_label, is_zip_magic, sanitize_zip_name};
use crate::drop_transport::{DropTransport, TransportPollState};
use anyhow::{Context, Result, anyhow};
use braid_platform::{AlertKind, NotificationPayload};
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tracing::{debug, info, warn};

/// The never-wired source: the unconfigured ingestor carries it so the
/// struct stays total without ever touching the network (A2: zero calls).
#[derive(Debug, Clone, Copy, Default)]
struct UnwiredSource;

#[async_trait::async_trait]
impl HttpSource for UnwiredSource {
    async fn open(
        &self,
        _url: &str,
        _headers: &[(String, String)],
        _range_start: Option<u64>,
    ) -> Result<(u16, Box<dyn HttpTransfer + Send>)> {
        Err(anyhow!(
            "the unconfigured Drop Inbox never fetches (M135 A2: zero calls)"
        ))
    }
}

/// One sync pass' answer (M135 T2): how many archives arrived and the
/// transport state the next poll must present (the conditional-request
/// token).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Archives landed in the downloads directory this pass.
    pub arrived: usize,
    /// The state the next poll resumes from (T2).
    pub state: TransportPollState,
}

/// The transport-agnostic Drop Inbox ingestor (M135 T1/T2/T3): one object
/// over one configured transport. The unconfigured shape answers sync
/// passes with zero work (A2); the configured shape lists conditionally,
/// downloads through the manager pipeline (the same `.part`/inspection/
/// rename path for every transport), lands the archive in the artifact
/// store (T3, best-effort) and deletes the remote (INV-06).
pub struct DropIngestor {
    /// `None` = unconfigured: every sync pass is a no-op (A2).
    transport: Option<Box<dyn DropTransport>>,
    /// The manager over the routing source — one pipeline for every
    /// transport (`file://` local, else remote).
    manager: DownloadManager<Arc<dyn HttpSource>>,
    /// The landing directory (usually `~/Downloads`).
    downloads_dir: PathBuf,
    /// The per-entry byte cap (INV-13; the audited 512 MiB release cap).
    max_entry_bytes: u64,
    /// Entries whose remote delete failed — skipped on later polls so a
    /// transport hiccup never re-downloads (INV-06 degraded mode), bounded
    /// oldest-first (INV-13).
    consumed: Mutex<VecDeque<String>>,
    /// The artifact store sink (T3); `None` keeps Downloads-only capture.
    artifacts: Option<Arc<braid_store::artifacts::ArtifactService>>,
}

/// The consumed-set bound (INV-13): a bounded, oldest-evicting memory of
/// entries whose remote delete failed.
const CONSUMED_CAP: usize = 256;

impl DropIngestor {
    /// Builds a configured ingestor (the tests and the demo drive this
    /// directly with fakes; the daemon path builds the transport with
    /// [`build_transport`] first).
    ///
    /// # Errors
    ///
    /// Fails when the downloads directory cannot be created.
    pub fn new(
        transport: Option<Box<dyn DropTransport>>,
        source: Arc<dyn HttpSource>,
        downloads_dir: PathBuf,
        max_entry_mib: u64,
    ) -> Result<Self> {
        fs::create_dir_all(&downloads_dir)?;
        Ok(Self {
            transport,
            manager: DownloadManager::new(source),
            downloads_dir,
            max_entry_bytes: max_entry_mib.saturating_mul(1024 * 1024),
            consumed: Mutex::new(VecDeque::new()),
            artifacts: None,
        })
    }

    /// The unconfigured ingestor (A2): no transport, no fetch source —
    /// a sync pass answers with zero work and there is structurally
    /// nothing to issue a call with.
    #[must_use]
    pub fn unconfigured() -> Self {
        Self {
            transport: None,
            manager: DownloadManager::new(Arc::new(UnwiredSource)),
            downloads_dir: PathBuf::new(),
            max_entry_bytes: 0,
            consumed: Mutex::new(VecDeque::new()),
            artifacts: None,
        }
    }

    /// Wires the artifact-store sink (T3). Chain after [`Self::new`].
    #[must_use]
    pub fn with_artifacts(
        mut self,
        artifacts: Option<Arc<braid_store::artifacts::ArtifactService>>,
    ) -> Self {
        self.artifacts = artifacts;
        self
    }

    /// One sync pass (T2): a conditional list, then per-entry fetch →
    /// inspect → land → delete. Unconfigured: zero work, zero calls (A2).
    ///
    /// # Errors
    ///
    /// Bubbles only a failed *listing* — per-entry failures are logged and
    /// skipped so one bad artifact never starves the rest (the audited
    /// posture).
    pub async fn sync_once(
        &self,
        state: &TransportPollState,
        notifier: &dyn braid_platform::Notifier,
        gate: &crate::notify_policy::NotifyGate,
    ) -> Result<SyncReport> {
        let Some(transport) = &self.transport else {
            // A2: unconfigured → zero calls, honest empty report.
            return Ok(SyncReport {
                arrived: 0,
                state: state.clone(),
            });
        };
        let (listing, next_state) = transport.list(Some(state)).await?;
        if listing.unchanged {
            debug!(target: "drop_inbox", "conditional poll: unchanged (T2)");
            return Ok(SyncReport {
                arrived: 0,
                state: next_state,
            });
        }
        let mut arrived = 0usize;
        for entry in &listing.entries {
            if self.is_consumed(&entry.id) {
                debug!(target: "drop_inbox", entry = %entry.id, "skipping a consumed entry (delete failed earlier; INV-06)");
                continue;
            }
            let Some(clean_name) = sanitize_zip_name(&entry.name) else {
                warn!(target: "drop_inbox", name = %entry.name, "skipping an unsafe or non-zip name");
                continue;
            };
            if entry.size == 0 || entry.size > self.max_entry_bytes {
                warn!(target: "drop_inbox", entry = %entry.id, size = entry.size, "skipping an out-of-bounds size");
                continue;
            }
            let plan = match transport.fetch_plan(entry).await {
                Ok(plan) => plan,
                Err(err) => {
                    warn!(target: "drop_inbox", entry = %entry.id, error = %err, "fetch descriptor failed");
                    continue;
                }
            };
            let mut request = DownloadRequest::new(&plan.url, &clean_name);
            request.headers = plan.headers;
            request.limits.max_bytes = self.max_entry_bytes;
            request.first_bytes_validator = Some(Arc::new(|first: &[u8]| is_zip_magic(first)));
            request.pre_rename_check = Some(drop_pre_rename_check(clean_name.clone()));
            let receipt = match self.manager.download(&request, &self.downloads_dir).await {
                Ok(receipt) => receipt,
                Err(err) => {
                    warn!(target: "drop_inbox", entry = %entry.id, error = %err, "download failed; the entry stays for the next poll");
                    continue;
                }
            };
            self.ingest_into_artifact_store(&receipt).await;
            // INV-06: consume the remote so it never re-downloads. A failed
            // delete marks the entry consumed for this session (bounded
            // set, INV-13) instead of risking a duplicate capture (INV-14).
            if let Err(err) = transport.delete(entry).await {
                warn!(target: "drop_inbox", entry = %entry.id, error = %err, "remote delete failed; the entry is consumed for this session (INV-06 degraded)");
                self.mark_consumed(&entry.id);
            }
            let file_label = receipt
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("archive.zip")
                .to_string();
            let repo_label = infer_repo_label(&file_label);
            // M110: the artifact banner is policy-gated through the
            // spawn-captured snapshot — a suppress/hold decision keeps the
            // archive ingestion itself untouched (INV-06 exactly-once).
            let out = gate.decide(
                braid_model::notify_policy::NotificationKind::Artifact,
                &repo_label,
                "drop",
                "",
                false,
                false,
            );
            match &out {
                braid_model::notify_policy::Decision::Notify { actions, .. }
                    if actions.contains(&braid_model::notify_policy::PolicyAction::Banner) =>
                {
                    notifier.notify(&NotificationPayload {
                        repo_name: repo_label,
                        browser: "drop".to_string(),
                        window_id: 0,
                        tab_id: 0,
                        url: String::new(),
                        kind: AlertKind::DropInboxZip,
                        raw_title: file_label,
                        ..NotificationPayload::default()
                    });
                }
                _ => {
                    tracing::debug!(
                        target: "drop_inbox",
                        reason = %crate::notify_policy::reason_of(&out),
                        "artifact banner held by the notification policy"
                    );
                }
            }
            arrived += 1;
        }
        Ok(SyncReport {
            arrived,
            state: next_state,
        })
    }

    /// T3 — lands the archive in the artifact store (origin
    /// `drop_inbox`): CAS-deduped, quota-checked, safety-reported.
    /// Best-effort by contract: the Downloads copy is the user-facing
    /// deliverable, a full store never blocks the landing (the warning
    /// surfaces in the logs).
    async fn ingest_into_artifact_store(&self, receipt: &crate::download::DownloadReceipt) {
        let Some(service) = &self.artifacts else {
            return;
        };
        let path = receipt.path.clone();
        let name = receipt.final_name.clone();
        let service = Arc::clone(service);
        let ingested = tokio::task::spawn_blocking(move || -> Result<String> {
            let bytes = std::fs::read(&path)
                .with_context(|| format!("artifact ingest read failed: {}", path.display()))?;
            let request = braid_store::artifacts::IngestRequest {
                name,
                kind: braid_model::artifact::ArtifactKind::Archive,
                bytes,
                session: None,
                platform: "drop-inbox".to_string(),
                url: None,
                repo: None,
                worktree: None,
                origin: braid_model::artifact::ArtifactOrigin::DropInbox,
            };
            service
                .ingest(&request)
                .map(|ingested| ingested.id)
                .context("artifact ingest failed")
        })
        .await;
        match ingested {
            Ok(Ok(id)) => {
                info!(target: "drop_inbox", artifact = %id, "archive landed in the artifact store (T3)");
            }
            Ok(Err(err)) => {
                warn!(target: "drop_inbox", error = %err, "artifact-store ingest skipped (Downloads copy kept)");
            }
            Err(err) => {
                warn!(target: "drop_inbox", error = %err, "artifact-store ingest task failed");
            }
        }
    }

    fn is_consumed(&self, id: &str) -> bool {
        self.consumed
            .lock()
            .is_ok_and(|consumed| consumed.iter().any(|seen| seen == id))
    }

    fn mark_consumed(&self, id: &str) {
        if let Ok(mut consumed) = self.consumed.lock() {
            if consumed.len() >= CONSUMED_CAP {
                consumed.pop_front();
            }
            consumed.push_back(id.to_string());
        }
    }
}
