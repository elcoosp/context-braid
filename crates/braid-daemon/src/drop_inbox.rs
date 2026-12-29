//! Drop Inbox receiver (M135, `docs/milestones/M135.md`): polls the
//! configured drop transports for agent-produced ZIP artifacts, streams
//! them through the [`crate::download::DownloadManager`] (INV-06: `.part`
//! → validate → inspect → atomic rename → delete remote) and raises a
//! notification per arrival.
//!
//! M135 T1 generalizes the audited GitHub-release flow into the
//! [`crate::drop_transport::DropTransport`] seam: the same GitHub release
//! transport (migrated, A3), a GitHub repo branch, a local watched folder
//! (an iCloud Drive folder is the same seam) and an S3-compatible bucket.
//! T2 replaces the unconditional two-pass ritual with the
//! [`crate::drop_scheduler`] windows (≤ 3 polls per completed turn,
//! conditional requests, zero polls when unconfigured). T3 lands every
//! archive in the M131 artifact store (origin `drop_inbox`) beside the
//! Downloads copy. The M134 inspection gate still runs as the manager's
//! pre-rename check, so nothing lands un-inspected on any transport.

use crate::download::{HttpSource, PreRenameCheck, ReqwestHttpSource, RoutingHttpSource};
pub use crate::drop_ingestor::DropIngestor;
// The settings migration lives in `drop_settings.rs` (the M1 A3
// source-file budget); the audited import paths stay here.
use crate::drop_scheduler::PollWindows;
pub use crate::drop_settings::{
    SettingsMigrationOutcome, load_settings_with_store, migrate_drop_settings,
    relay_read_key_account, resolve_settings, s3_secret_account,
};
use crate::drop_transport::{DropHttp, ReqwestDropHttp, TransportPollState, build_transport};
use anyhow::{Context, Result, anyhow};
use braid_platform::secrets::SecretStore;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tracing::{info, warn};

static SYNC_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// The on-disk `drop.json` document (M74 T1): the legacy format carries
/// the plaintext token; the migrated format omits it (the token lives in
/// the secret store under [`braid_git::vault::DROP_SERVICE`]). M135 T4
/// adds the optional `transport` key (the absence selects the audited
/// GitHub-release transport, A3); the doctor's audit tolerates both
/// shapes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DropConfigFile {
    /// The `owner/repo` slug hosting the Drop Inbox release.
    pub repo: String,
    /// The release id whose assets are pulled.
    pub release_id: u64,
    /// The legacy plaintext token — absent after migration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// The M135 transport key (T4); absent on legacy documents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
}

/// The result of one `drop.json` load/migration pass (M74 T1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationOutcome {
    /// The configuration the inbox should run with, when loadable.
    pub config: Option<DropConfig>,
    /// Whether the plaintext token was moved into the store and scrubbed
    /// from the file during this pass.
    pub migrated: bool,
}

/// The runtime Drop Inbox configuration: the resolved token (vault-backed
/// after migration) plus the release coordinates. (Pre-M135 shape, kept
/// for the M74 migration seam and the doctor's audit.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropConfig {
    /// The `owner/repo` slug.
    pub repo: String,
    /// The release id.
    pub release_id: u64,
    /// The resolved bearer token.
    pub token: String,
}

/// M74 T1 ("migrate `drop.json` tokens"): loads the Drop Inbox document and
///, when the store persists across restarts, moves a plaintext token into
/// it (per-service item) and rewrites the file without the token. On a
/// session-only store the plaintext file is kept untouched — the honest
/// degraded mode (INV-15), which the doctor's `forge.credentials` check
/// surfaces as a warning.
#[must_use]
pub fn migrate_drop_token(raw: &str, store: &dyn SecretStore) -> MigrationOutcome {
    let parsed: DropConfigFile = serde_json::from_str(raw).unwrap_or_default();
    if parsed.repo.trim().is_empty() || parsed.release_id == 0 {
        return MigrationOutcome {
            config: None,
            migrated: false,
        };
    }
    let plaintext = parsed
        .token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    let (token, migrated) = match &plaintext {
        Some(plain) if store.persistent() => {
            let stored = store
                .set(
                    braid_git::vault::DROP_SERVICE,
                    braid_git::vault::GITHUB_ACCOUNT,
                    plain.as_bytes(),
                )
                .is_ok();
            // M136 T3: record the credential's issuance provenance so the
            // rotation reminder has a real timestamp to compare against.
            if stored {
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0_u64, |duration| {
                        u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
                    });
                // best-effort bookkeeping: the issued-at stamp is advisory (M29 rationale)
                let _ = crate::drop_auth::record_credential_issued_at(store, now_ms);
            }
            (plain.clone(), stored)
        }
        Some(plain) => (plain.clone(), false),
        None => match store
            .get(
                braid_git::vault::DROP_SERVICE,
                braid_git::vault::GITHUB_ACCOUNT,
            )
            .ok()
            .flatten()
        {
            Some(bytes) => (String::from_utf8_lossy(&bytes).into_owned(), false),
            None => {
                return MigrationOutcome {
                    config: None,
                    migrated: false,
                };
            }
        },
    };
    if migrated {
        let scrubbed = DropConfigFile {
            repo: parsed.repo.clone(),
            release_id: parsed.release_id,
            token: None,
            transport: parsed.transport.clone(),
        };
        if let Ok(json) = serde_json::to_string(&scrubbed)
            && let Some(path) = drop_config_path()
        {
            // Create the rewritten document owner-only from the first byte.
            // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
            use std::io::Write as _;
            use std::os::unix::fs::OpenOptionsExt as _;
            if let Ok(mut file) = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)
            {
                // best-effort write; the next load re-migrates on failure.
                let _ = file.write_all(json.as_bytes());
            }
            harden_drop_config_permissions(&path);
        }
    }
    MigrationOutcome {
        config: Some(DropConfig {
            repo: parsed.repo,
            release_id: parsed.release_id,
            token,
        }),
        migrated,
    }
}

/// The `drop.json` path (`dirs::data_dir()/ContextBraid/drop.json`), shared
/// by the loader and the doctor's credential audit.
#[must_use]
pub fn drop_config_path() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("ContextBraid").join("drop.json"))
}

/// Forces the owner-only mode (0600) on `drop.json` — the document can
/// carry a plaintext S3 secret, relay read key or legacy token, so it must
/// never stay group/world readable (best-effort: a read-only file stays
/// as-is and the doctor check reports it).
pub fn harden_drop_config_permissions(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if meta.permissions().mode() & 0o777 == 0o600 {
        return;
    }
    let mut perms = meta.permissions();
    perms.set_mode(0o600);
    // best-effort filesystem hygiene; failure is non-fatal (M29 rationale).
    let _ = fs::set_permissions(path, perms);
}

/// M25 (`docs/milestones/M25.md` T1): public so the fuzz target and the
/// property suite can exercise it (`drop_inbox_properties`); release-asset
/// names arrive from a remote API (INV-11: untrusted content is data) and
/// are reduced to a bare, non-dot, `.zip`-suffixed file name before
/// anything touches the downloads directory. `None` for anything else.
#[must_use]
pub fn sanitize_zip_name(raw: &str) -> Option<String> {
    let file_name = Path::new(raw).file_name()?.to_str()?.trim();
    if file_name.is_empty()
        || file_name.starts_with('.')
        || !file_name.to_ascii_lowercase().ends_with(".zip")
    {
        return None;
    }
    Some(file_name.to_string())
}

pub(crate) fn infer_repo_label(clean_name: &str) -> String {
    // M133 T2: the naming template's repo segment is the shared inference
    // (the manager's `{repo}--{timestamp}--{short-hash}` names parse the
    // same way).
    let label = crate::download::repo_label_from(clean_name);
    if label == "drop" {
        "Drop Inbox".to_string()
    } else {
        label
    }
}

/// ZIP local-file-header magic (M24 T3 characterization seam: the
/// `.part` validation before the atomic rename, INV-06).
#[must_use]
pub(crate) fn is_zip_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04])
}

/// The M85 secret scanner adapted to the M134 inspector seam (T2): the
/// daemon owns the wiring so `braid-store` stays dependency-light.
pub(crate) struct DropSecretScanner;

impl braid_store::inspection::EntrySecretScanner for DropSecretScanner {
    fn scan_entry(&self, entry_name: &str, text: &str) -> Vec<braid_store::inspection::SecretHint> {
        braid_git::scan_text(text, entry_name, &braid_git::ScanOptions::default())
            .findings
            .into_iter()
            .map(|finding| braid_store::inspection::SecretHint {
                rule_id: finding.rule_id,
                entry: entry_name.to_string(),
            })
            .collect()
    }
}

/// The bounded M134 inspection of a downloaded drop archive (T1/T2):
/// central-directory analysis only, zero extraction.
pub(crate) fn inspect_drop_archive(path: &Path) -> Result<braid_store::inspection::ArchiveReport> {
    use braid_store::inspection::ArchiveInspector as _;
    let file = fs::File::open(path).context("archive unreadable for inspection")?;
    let inspector = braid_store::inspection::ZipInspector::new(
        braid_store::inspection::InspectionLimits::default(),
    )
    .with_secret_scanner(Arc::new(DropSecretScanner));
    inspector.inspect(Box::new(file))
}

/// The M134 pre-rename gate as the manager expects it: `block` fails the
/// pass closed, `warn` logs for review, `ok` lands (INV-11/INV-12).
pub(crate) fn drop_pre_rename_check(gate_name: String) -> PreRenameCheck {
    Arc::new(move |candidate: &Path| {
        let report = inspect_drop_archive(candidate)?;
        match report.level {
            braid_store::inspection::SafetyLevel::Block => Err(anyhow!(
                "unsafe archive ({})",
                report.to_model_report().notes
            )),
            braid_store::inspection::SafetyLevel::Warn => {
                warn!(
                    target: "drop_inbox",
                    archive = %gate_name,
                    findings = %report.to_model_report().notes,
                    "drop archive flagged for review"
                );
                Ok(())
            }
            braid_store::inspection::SafetyLevel::Ok => Ok(()),
        }
    })
}

/// The daemon's drop HTTP client (the audited user-agent + no native-tls).
fn default_drop_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("contextbraid-daemon")
        .build()
        .context("failed to build the drop inbox HTTP client")
}

/// The T3 artifact-store sink over the daemon's default store/CAS roots.
/// Runs on the blocking pool (INV-01): the SQLite open is file IO.
async fn default_artifact_sink() -> Option<Arc<braid_store::artifacts::ArtifactService>> {
    tokio::task::spawn_blocking(|| -> Option<Arc<braid_store::artifacts::ArtifactService>> {
        let (db, _notice) = braid_store::SqliteStore::open(&braid_store::default_db_path()).ok()?;
        let service = braid_store::artifacts::ArtifactService::new(
            &braid_store::artifacts::ArtifactService::default_root(),
            Arc::new(Mutex::new(Box::new(db))),
            None,
            Arc::new(braid_store::artifacts::DesktopOpener),
        )
        .ok()?;
        Some(Arc::new(service))
    })
    .await
    .ok()
    .flatten()
}

/// The daemon-side ingestor for the real configuration: unconfigured
/// stays `None` (A2 — the caller schedules zero polls).
async fn default_ingestor() -> Result<Option<DropIngestor>> {
    let Some((settings, token)) =
        load_settings_with_store(&*braid_platform::secrets::default_secret_store())
    else {
        return Ok(None);
    };
    let http: Arc<dyn DropHttp> = Arc::new(ReqwestDropHttp::new(default_drop_client()?));
    let transport = build_transport(&settings, http, token)?;
    let source: Arc<dyn HttpSource> = Arc::new(RoutingHttpSource::new(ReqwestHttpSource::new(
        default_drop_client()?,
    )));
    let downloads_dir =
        dirs::download_dir().ok_or_else(|| anyhow!("could not resolve ~/Downloads"))?;
    let ingestor = DropIngestor::new(Some(transport), source, downloads_dir, 512)?;
    Ok(Some(ingestor.with_artifacts(default_artifact_sink().await)))
}

/// Drop Inbox synchronization pass (M135): one conditional poll over the
/// configured transport (T2's immediate window). Returns the number of
/// archives saved. Unconfigured: zero calls, `Ok(0)` (A2). The artifact
/// banner is gated through the caller's M110 policy snapshot.
///
/// # Errors
///
/// Returns an error when configuration loading or the listing fails.
pub async fn sync_drop_inbox(
    notifier: &dyn braid_platform::Notifier,
    gate: &crate::notify_policy::NotifyGate,
) -> Result<usize> {
    let Some(ingestor) = default_ingestor().await? else {
        return Ok(0);
    };
    let report = ingestor
        .sync_once(&TransportPollState::default(), notifier, gate)
        .await?;
    Ok(report.arrived)
}

/// Spawns a deduplicated scheduled Drop Inbox turn (M135 T2): the
/// [`PollWindows`] offsets replace the unconditional two-pass ritual —
/// three polls maximum per completed turn, the transport state carried
/// between them so unchanged turns stop early. Unconfigured: the task
/// exits without a single call (A2). The M110 policy snapshot is captured
/// at spawn: the task runs detached with no state access (INV-01), and a
/// suppress decision holds the banner while the ingestion stays INV-06.
pub fn spawn_sync_drop_inbox(
    notifier: Arc<dyn braid_platform::Notifier>,
    gate: crate::notify_policy::NotifyGate,
) {
    if SYNC_IN_FLIGHT
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    tokio::spawn(async move {
        let windows = PollWindows::default();
        let offsets = windows.turn_poll_offsets();
        let ingestor = match default_ingestor().await {
            Ok(Some(ingestor)) => ingestor,
            Ok(None) => {
                info!("drop_inbox: unconfigured — no polls scheduled (M135 A2)");
                SYNC_IN_FLIGHT.store(false, Ordering::SeqCst);
                return;
            }
            Err(err) => {
                warn!("drop_inbox configuration failed; no polls scheduled: {err:#}");
                SYNC_IN_FLIGHT.store(false, Ordering::SeqCst);
                return;
            }
        };
        let mut previous = Duration::from_secs(0);
        let mut state = TransportPollState::default();
        for offset in offsets {
            if offset > previous {
                tokio::time::sleep(offset.saturating_sub(previous)).await;
            }
            previous = offset;
            match ingestor.sync_once(&state, notifier.as_ref(), &gate).await {
                Ok(report) => {
                    state = report.state;
                    if report.arrived > 0 {
                        info!("drop_inbox poll landed {} archive(s)", report.arrived);
                    }
                }
                Err(err) => warn!("drop_inbox poll error: {err:#}"),
            }
        }
        SYNC_IN_FLIGHT.store(false, Ordering::SeqCst);
    });
}

#[cfg(test)]
mod tests {
    use super::{infer_repo_label, inspect_drop_archive, is_zip_magic, sanitize_zip_name};
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use zip::write::SimpleFileOptions;

    /// M24 T3 — "drop inbox filename handling": only real `.zip` basenames
    /// survive, path traversal is reduced to the basename, hidden and
    /// non-zip names are rejected outright (INV-06).
    #[test]
    fn zip_name_sanitization_rejects_unsafe_names() {
        assert_eq!(
            sanitize_zip_name("../escape/artifact.zip").unwrap_or_default(),
            "artifact.zip",
            "traversal is reduced to the basename"
        );
        assert_eq!(
            sanitize_zip_name("  spaced.zip  ").unwrap_or_default(),
            "spaced.zip",
            "surrounding whitespace is trimmed"
        );
        assert!(sanitize_zip_name(".hidden.zip").is_none(), "hidden file");
        assert!(sanitize_zip_name("archive.rar").is_none(), "non-zip");
        assert!(sanitize_zip_name("").is_none(), "empty");
        assert!(sanitize_zip_name("no_extension").is_none());
    }

    /// M24 T3 — "drop inbox filename handling": the repo label is the
    /// `--`-prefixed stem, with the generic fallback.
    #[test]
    fn repo_label_inference() {
        assert_eq!(infer_repo_label("my-repo--artifact.zip"), "my-repo");
        assert_eq!(infer_repo_label("plain.zip"), "Drop Inbox");
        assert_eq!(infer_repo_label("--lead.zip"), "Drop Inbox");
    }

    /// M24 T3 — the `.part` validation (INV-06): only the ZIP local-file
    /// header magic is accepted before the atomic rename.
    #[test]
    fn zip_magic_validation_fails_closed() {
        assert!(is_zip_magic(&[0x50, 0x4B, 0x03, 0x04, 0x14]));
        assert!(!is_zip_magic(&[0x50, 0x4B, 0x05, 0x06]), "empty zip EOCD");
        assert!(!is_zip_magic(b"<html>"));
        assert!(!is_zip_magic(&[]), "empty payload");
        let _: Option<PathBuf> = None;
    }

    /// M134 — the Drop Inbox gate: a clean archive inspects `ok`, a
    /// zip-slip archive is `block` (the sync pass fails closed and
    /// deletes the `.part`), and a garbage file errors (INV-11/INV-12).
    #[test]
    fn drop_archive_gate_classifies_before_rename() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let write = |name: &str, bytes: &[u8]| -> anyhow::Result<PathBuf> {
            let path = dir.path().join(name);
            fs::write(&path, bytes)?;
            Ok(path)
        };
        let clean = {
            let mut buf = Cursor::new(Vec::new());
            {
                let mut writer = zip::ZipWriter::new(&mut buf);
                writer.start_file("src/main.rs", SimpleFileOptions::default())?;
                std::io::Write::write_all(&mut writer, b"fn main() {}")?;
                writer.finish()?;
            }
            write("clean.zip", &buf.into_inner())?
        };
        let report = inspect_drop_archive(&clean)?;
        assert_eq!(
            report.level,
            braid_store::inspection::SafetyLevel::Ok,
            "clean archive passes the gate"
        );
        assert!(
            report
                .findings
                .iter()
                .all(|f| f.severity != braid_store::inspection::FindingSeverity::Block)
        );

        let hostile = {
            let mut buf = Cursor::new(Vec::new());
            {
                let mut writer = zip::ZipWriter::new(&mut buf);
                writer.start_file("../escape.txt", SimpleFileOptions::default())?;
                std::io::Write::write_all(&mut writer, b"traversal")?;
                writer.finish()?;
            }
            write("hostile.zip", &buf.into_inner())?
        };
        let report = inspect_drop_archive(&hostile)?;
        assert_eq!(
            report.level,
            braid_store::inspection::SafetyLevel::Block,
            "zip-slip archive is blocked before the rename"
        );

        let garbage = write("garbage.zip", b"<html>not a zip</html>")?;
        assert!(
            inspect_drop_archive(&garbage).is_err(),
            "unparseable archive fails closed"
        );
        Ok(())
    }
}
