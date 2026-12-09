//! Drop Inbox receiver: polls a GitHub Release for agent-produced ZIP assets,
//! streams them to `~/Downloads` (INV-06: `.part` → validate → atomic rename →
//! delete remote) and raises a notification per arrival.
//!
//! M133 (`docs/milestones/M133.md` T1): the `curl` subprocesses and the
//! whole-file magic check are gone — the asset list and the remote delete
//! ride the native reqwest (rustls) client and the transfer runs through the
//! [`crate::download::DownloadManager`] (streaming `.part`, resume, size
//! limits, SHA-256, atomic rename), with the M134 inspection gate wired as
//! the manager's pre-rename check so nothing lands un-inspected.

use crate::download::{DownloadManager, DownloadRequest, ReqwestHttpSource};
use anyhow::{Context, Result, anyhow};
use braid_platform::secrets::SecretStore;
use braid_platform::{AlertKind, NotificationPayload};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tracing::{info, warn};

static SYNC_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Deserialize)]
struct ReleaseAsset {
    id: u64,
    name: String,
    size: u64,
}

/// The on-disk `drop.json` document (M74 T1): the legacy format carries the
/// plaintext token; the migrated format omits it (the token lives in the
/// secret store under [`braid_git::vault::DROP_SERVICE`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DropConfigFile {
    /// The `owner/repo` slug hosting the Drop Inbox release.
    pub repo: String,
    /// The release id whose assets are pulled.
    pub release_id: u64,
    /// The legacy plaintext token — absent after migration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// The runtime Drop Inbox configuration: the resolved token (vault-backed
/// after migration) plus the release coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropConfig {
    /// The `owner/repo` slug.
    pub repo: String,
    /// The release id.
    pub release_id: u64,
    /// The resolved bearer token.
    pub token: String,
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
        };
        if let Ok(json) = serde_json::to_string(&scrubbed)
            && let Some(path) = drop_config_path()
        {
            // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
            let _ = fs::write(&path, json);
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

fn load_config() -> Option<DropConfig> {
    let store = braid_platform::secrets::default_secret_store();
    load_config_with_store(&*store)
}

/// The store-parameterized loader (tests inject the in-memory store).
fn load_config_with_store(store: &dyn SecretStore) -> Option<DropConfig> {
    let path = drop_config_path()?;
    let raw = fs::read_to_string(path).ok()?;
    let outcome = migrate_drop_token(&raw, store);
    if outcome.migrated {
        info!("drop.json token migrated into the secret store (M74 T1)");
    } else if outcome.config.is_some()
        && outcome
            .config
            .as_ref()
            .is_some_and(|cfg| !cfg.token.is_empty())
    {
        // The token rides in plaintext (session-only store) or in the
        // store; a plaintext presence is the doctor's warn case.
        warn!("drop.json still carries a plaintext token (no persistent secret store)");
    }
    let cfg = outcome.config?;
    if cfg.repo.trim().is_empty() || cfg.token.trim().is_empty() || cfg.release_id == 0 {
        return None;
    }
    Some(cfg)
}

/// M25 (`docs/milestones/M25.md` T1): public so the fuzz target and the
/// property suite can exercise it (`drop_inbox_properties`); release-asset
/// names arrive from the GitHub API (INV-11: untrusted content is data) and
/// are reduced to a bare, non-dot, `.zip`-suffixed file name before anything
/// touches the downloads directory. `None` for anything else.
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

fn infer_repo_label(clean_name: &str) -> String {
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

fn auth_headers(cfg: &DropConfig) -> Vec<(String, String)> {
    vec![
        ("Accept".into(), "application/vnd.github+json".into()),
        ("X-GitHub-Api-Version".into(), "2022-11-28".into()),
        (
            "Authorization".into(),
            format!("Bearer {}", cfg.token.trim()),
        ),
    ]
}

/// M133 T1: the asset listing rides the native reqwest client (rustls) —
/// no `curl` subprocess (A1: no process spawning for forge data).
async fn fetch_release_assets(
    client: &reqwest::Client,
    cfg: &DropConfig,
) -> Result<Vec<ReleaseAsset>> {
    let url = format!(
        "https://api.github.com/repos/{}/releases/{}/assets",
        cfg.repo.trim().trim_start_matches('/'),
        cfg.release_id
    );
    let mut request = client.get(&url).timeout(Duration::from_secs(15));
    for (name, value) in auth_headers(cfg) {
        request = request.header(name, value);
    }
    let response = request
        .send()
        .await
        .context("failed to list release assets")?;
    let status = response.status();
    let body = response
        .text()
        .await
        .context("release assets body read failed")?;
    if !status.is_success() {
        return Err(anyhow!(
            "github assets list failed: HTTP {}",
            status.as_u16()
        ));
    }
    serde_json::from_str(&body).context("invalid GitHub release assets JSON")
}

/// M133 T1: the transfer runs through the [`DownloadManager`] — streaming
/// `.part`, resume, size limits, streamed first-chunk ZIP magic check, the
/// M134 inspection gate as the pre-rename check, atomic rename, and the
/// content-addressed naming template (T2). The remote asset is deleted
/// after the archive landed (INV-06: never re-download).
async fn download_and_delete_asset(
    client: &reqwest::Client,
    manager: &DownloadManager<ReqwestHttpSource>,
    cfg: &DropConfig,
    asset: &ReleaseAsset,
    downloads_dir: &Path,
) -> Result<PathBuf> {
    let clean_name = sanitize_zip_name(&asset.name)
        .ok_or_else(|| anyhow!("ignoring non-zip or unsafe asset name: {}", asset.name))?;
    if asset.size == 0 || asset.size > 512 * 1024 * 1024 {
        return Err(anyhow!("asset {clean_name} out of allowed size bounds"));
    }

    let asset_url = format!(
        "https://api.github.com/repos/{}/releases/assets/{}",
        cfg.repo.trim().trim_start_matches('/'),
        asset.id
    );
    let mut request = DownloadRequest::new(&asset_url, &clean_name);
    request.headers = vec![
        ("Accept".into(), "application/octet-stream".into()),
        ("X-GitHub-Api-Version".into(), "2022-11-28".into()),
        (
            "Authorization".into(),
            format!("Bearer {}", cfg.token.trim()),
        ),
    ];
    request.limits.max_bytes = 512 * 1024 * 1024;
    request.first_bytes_validator = Some(Arc::new(|first: &[u8]| is_zip_magic(first)));
    // M134 (`docs/milestones/M134.md`): the archive is inspected before it
    // lands in Downloads — `block` fails closed (INV-11: untrusted content
    // is data; INV-12: the refusal states why), `warn` arrives with a note
    // in the logs, and the M85 secret scanner rides the inspector's
    // content-scan seam (T2). The manager runs this gate on the blocking
    // pool and deletes the `.part` when it rejects (INV-01).
    let gate_name = clean_name.clone();
    request.pre_rename_check = Some(Arc::new(move |candidate: &Path| {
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
    }));

    let receipt = manager.download(&request, downloads_dir).await?;

    // INV-06: delete the processed remote asset so it never re-downloads —
    // the native client replaced the curl subprocess (M133 T1).
    let mut delete = client.delete(&asset_url).timeout(Duration::from_secs(15));
    for (name, value) in auth_headers(cfg) {
        delete = delete.header(name, value);
    }
    if let Err(err) = delete.send().await {
        warn!(target: "drop_inbox", asset = %clean_name, error = %err, "remote asset delete failed (best effort)");
    }

    info!(
        "drop_inbox: saved {} -> {} (sha256 {}, resumed from {:?})",
        asset.name,
        receipt.path.display(),
        &receipt.sha256[..8.min(receipt.sha256.len())],
        receipt.resumed_from
    );
    Ok(receipt.path)
}

/// Drop Inbox synchronization pass (async, M133 T1): the reqwest client and
/// the download manager are INV-01-native (no blocking calls on the async
/// loop — the inspection gate and file IO run on the blocking pool).
/// Returns the number of archives saved.
///
/// # Errors
///
/// Returns an error when configuration loading, asset listing or downloading
/// fails.
pub async fn sync_drop_inbox(notifier: &dyn braid_platform::Notifier) -> Result<usize> {
    let Some(cfg) = load_config() else {
        return Ok(0);
    };
    let downloads_dir =
        dirs::download_dir().ok_or_else(|| anyhow!("could not resolve ~/Downloads"))?;
    fs::create_dir_all(&downloads_dir)?;

    let client = reqwest::Client::builder()
        .user_agent("contextbraid-daemon")
        .build()
        .context("failed to build the drop inbox HTTP client")?;
    let manager = DownloadManager::new(ReqwestHttpSource::new(client.clone()));
    let assets = fetch_release_assets(&client, &cfg).await?;
    let mut arrived = 0usize;
    for asset in assets {
        match download_and_delete_asset(&client, &manager, &cfg, &asset, &downloads_dir).await {
            Ok(saved_path) => {
                arrived += 1;
                let file_label = saved_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("archive.zip");
                let repo_label = infer_repo_label(file_label);
                notifier.notify(&NotificationPayload {
                    repo_name: repo_label,
                    browser: "github".to_string(),
                    window_id: 0,
                    tab_id: 0,
                    url: String::new(),
                    kind: AlertKind::DropInboxZip,
                    raw_title: file_label.to_string(),
                });
            }
            Err(err) => warn!("drop_inbox: skipped {}: {err}", asset.name),
        }
    }
    Ok(arrived)
}

/// Spawns a deduplicated two-pass background Drop Inbox sync.
pub fn spawn_sync_drop_inbox(notifier: Arc<dyn braid_platform::Notifier>) {
    if SYNC_IN_FLIGHT
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    tokio::spawn(async move {
        let pass1 = Arc::clone(&notifier);
        match sync_drop_inbox(&*pass1).await {
            Err(err) => warn!("drop_inbox sync error (pass 1): {err:#}"),
            Ok(n) => info!("drop_inbox pass 1 complete: downloaded {n} archive(s)"),
        }
        tokio::time::sleep(Duration::from_secs(12)).await;
        let pass2 = Arc::clone(&notifier);
        match sync_drop_inbox(&*pass2).await {
            Err(err) => warn!("drop_inbox sync error (pass 2): {err:#}"),
            Ok(n) => info!("drop_inbox pass 2 complete: downloaded {n} archive(s)"),
        }
        SYNC_IN_FLIGHT.store(false, Ordering::SeqCst);
    });
}

/// ZIP local-file-header magic (M24 T3 characterization seam: the
/// `.part` validation before the atomic rename, INV-06).
#[must_use]
fn is_zip_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04])
}

/// The M85 secret scanner adapted to the M134 inspector seam (T2): the
/// daemon owns the wiring so `braid-store` stays dependency-light.
struct DropSecretScanner;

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
fn inspect_drop_archive(path: &Path) -> Result<braid_store::inspection::ArchiveReport> {
    use braid_store::inspection::ArchiveInspector as _;
    let file = fs::File::open(path).context("archive unreadable for inspection")?;
    let inspector = braid_store::inspection::ZipInspector::new(
        braid_store::inspection::InspectionLimits::default(),
    )
    .with_secret_scanner(std::sync::Arc::new(DropSecretScanner));
    inspector.inspect(Box::new(file))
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
