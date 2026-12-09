//! Drop Inbox receiver: polls a GitHub Release for agent-produced ZIP assets,
//! streams them to `~/Downloads` (INV-06: `.part` → validate → atomic rename →
//! delete remote) and raises a notification per arrival.

use anyhow::{Context, Result, anyhow};
use braid_platform::secrets::SecretStore;
use braid_platform::{AlertKind, NotificationPayload};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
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

fn unique_download_path(downloads_dir: &Path, clean_name: &str) -> PathBuf {
    let candidate = downloads_dir.join(clean_name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = clean_name.strip_suffix(".zip").unwrap_or(clean_name);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    downloads_dir.join(format!("{stem}-{ts}.zip"))
}

fn infer_repo_label(clean_name: &str) -> String {
    clean_name
        .split_once("--")
        .map(|(prefix, _)| prefix.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Drop Inbox")
        .to_string()
}

fn fetch_release_assets(cfg: &DropConfig) -> Result<Vec<ReleaseAsset>> {
    let url = format!(
        "https://api.github.com/repos/{}/releases/{}/assets",
        cfg.repo.trim().trim_start_matches('/'),
        cfg.release_id
    );
    let out = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "15",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "X-GitHub-Api-Version: 2022-11-28",
            "-H",
            &format!("Authorization: Bearer {}", cfg.token.trim()),
            &url,
        ])
        .output()
        .context("failed to run curl for release assets")?;

    if !out.status.success() {
        return Err(anyhow!(
            "github assets list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    serde_json::from_slice(&out.stdout).context("invalid GitHub release assets JSON")
}

fn download_and_delete_asset(
    cfg: &DropConfig,
    asset: &ReleaseAsset,
    downloads_dir: &Path,
) -> Result<PathBuf> {
    let clean_name = sanitize_zip_name(&asset.name)
        .ok_or_else(|| anyhow!("ignoring non-zip or unsafe asset name: {}", asset.name))?;
    if asset.size == 0 || asset.size > 512 * 1024 * 1024 {
        return Err(anyhow!("asset {clean_name} out of allowed size bounds"));
    }

    let final_path = unique_download_path(downloads_dir, &clean_name);
    let tmp_path = final_path.with_extension("zip.part");
    let asset_url = format!(
        "https://api.github.com/repos/{}/releases/assets/{}",
        cfg.repo.trim().trim_start_matches('/'),
        asset.id
    );

    let dl = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "60",
            "-H",
            "Accept: application/octet-stream",
            "-H",
            "X-GitHub-Api-Version: 2022-11-28",
            "-H",
            &format!("Authorization: Bearer {}", cfg.token.trim()),
            "-o",
            &tmp_path.to_string_lossy(),
            &asset_url,
        ])
        .output()
        .context("failed to download drop asset")?;

    if !dl.status.success() {
        let _ = fs::remove_file(&tmp_path); // best-effort filesystem hygiene; failure is non-fatal.
        return Err(anyhow!(
            "asset download failed: {}",
            String::from_utf8_lossy(&dl.stderr).trim()
        ));
    }

    let is_zip = fs::read(&tmp_path).is_ok_and(|bytes| is_zip_magic(&bytes));
    if !is_zip {
        let _ = fs::remove_file(&tmp_path); // best-effort filesystem hygiene; failure is non-fatal.
        return Err(anyhow!("rejected {clean_name}: invalid ZIP magic bytes"));
    }

    // M134 (`docs/milestones/M134.md`): the archive is inspected before it
    // lands in Downloads — `block` fails closed (INV-11: untrusted content
    // is data; INV-12: the refusal states why), `warn` arrives with a note
    // in the logs, and the M85 secret scanner rides the inspector's
    // content-scan seam (T2).
    match inspect_drop_archive(&tmp_path) {
        Ok(report) => {
            if report.level == braid_store::inspection::SafetyLevel::Block {
                let notes = report.to_model_report().notes;
                let _ = fs::remove_file(&tmp_path); // best-effort filesystem hygiene; failure is non-fatal.
                return Err(anyhow!("rejected {clean_name}: unsafe archive ({notes})"));
            }
            if report.level == braid_store::inspection::SafetyLevel::Warn {
                warn!(
                    target: "drop_inbox",
                    archive = %clean_name,
                    findings = %report.to_model_report().notes,
                    "drop archive flagged for review"
                );
            }
        }
        Err(error) => {
            let _ = fs::remove_file(&tmp_path); // best-effort filesystem hygiene; failure is non-fatal.
            return Err(error.context(format!("rejected {clean_name}: inspection failed")));
        }
    }

    fs::rename(&tmp_path, &final_path).context("failed to move ZIP into Downloads")?;

    let _ = Command::new("curl") // deliberately unused binding; nothing to handle.
        .args([
            "-fsSL",
            "-X",
            "DELETE",
            "--max-time",
            "15",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "X-GitHub-Api-Version: 2022-11-28",
            "-H",
            &format!("Authorization: Bearer {}", cfg.token.trim()),
            &asset_url,
        ])
        .output();

    Ok(final_path)
}

/// Blocking Drop Inbox synchronization pass; returns the number of archives
/// saved.
///
/// # Errors
///
/// Returns an error when configuration loading, asset listing or downloading
/// fails.
pub fn sync_drop_inbox_blocking(notifier: &dyn braid_platform::Notifier) -> Result<usize> {
    let Some(cfg) = load_config() else {
        return Ok(0);
    };
    let downloads_dir =
        dirs::download_dir().ok_or_else(|| anyhow!("could not resolve ~/Downloads"))?;
    fs::create_dir_all(&downloads_dir)?;

    let assets = fetch_release_assets(&cfg)?;
    let mut arrived = 0usize;
    for asset in assets {
        match download_and_delete_asset(&cfg, &asset, &downloads_dir) {
            Ok(saved_path) => {
                arrived += 1;
                let file_label = saved_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("archive.zip");
                let repo_label = infer_repo_label(file_label);
                info!(
                    "drop_inbox: saved {} -> {}",
                    asset.name,
                    saved_path.display()
                );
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
        match tokio::task::spawn_blocking(move || sync_drop_inbox_blocking(&*pass1)).await {
            Ok(Err(err)) => warn!("drop_inbox sync error (pass 1): {err:#}"),
            Err(err) => warn!("drop_inbox join error (pass 1): {err}"),
            Ok(Ok(n)) => info!("drop_inbox pass 1 complete: downloaded {n} archive(s)"),
        }
        tokio::time::sleep(Duration::from_secs(12)).await;
        let pass2 = Arc::clone(&notifier);
        match tokio::task::spawn_blocking(move || sync_drop_inbox_blocking(&*pass2)).await {
            Ok(Err(err)) => warn!("drop_inbox sync error (pass 2): {err:#}"),
            Err(err) => warn!("drop_inbox join error (pass 2): {err}"),
            Ok(Ok(n)) => info!("drop_inbox pass 2 complete: downloaded {n} archive(s)"),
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
    use super::{
        infer_repo_label, inspect_drop_archive, is_zip_magic, sanitize_zip_name,
        unique_download_path,
    };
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

    /// M24 T3 — "drop inbox filename handling": a colliding download name
    /// gets a timestamped sibling instead of overwriting (INV-06 never
    /// re-download/overwrite).
    #[test]
    fn unique_download_path_avoids_collisions() -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "braid-m24-drop-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0_u128, |d| d.as_nanos())
        ));
        fs::create_dir_all(&dir)?;
        let original = dir.join("artifact.zip");
        let first = unique_download_path(&dir, "artifact.zip");
        assert_eq!(first, original, "free name is used as-is");
        fs::write(&original, b"PK")?;
        let second = unique_download_path(&dir, "artifact.zip");
        assert_ne!(second, original, "an existing name is never reused");
        assert!(
            second != original && second.to_string_lossy().contains("artifact"),
            "the sibling keeps the stem: {}",
            second.display()
        );
        assert!(
            second.extension().is_some_and(|e| e == "zip"),
            "stays a .zip"
        );
        let _ = fs::remove_dir_all(&dir); // best-effort filesystem hygiene; failure is non-fatal.
        Ok(())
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
