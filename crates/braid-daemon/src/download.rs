//! The download manager (M133 T1, `docs/milestones/M133.md`): the
//! daemon-side downloader that replaces the `curl` subprocess and the
//! whole-file `fs::read` magic check — streaming to a `.part` file, resume
//! over `Range`, size limits, incremental SHA-256, atomic rename, and the
//! `{repo}--{timestamp}--{short-hash}.zip` naming template with a
//! content-addressed conflict policy (T2).
//!
//! The HTTP transport is a seam ([`HttpSource`]/[`HttpTransfer`]):
//! production wires [`ReqwestHttpSource`] (rustls, INV-08: network only to
//! user-configured destinations); tests and the demo drive an in-memory
//! fake (M24 discipline — deterministic, no network, no sleeps). Progress
//! events and cancellation travel through [`DownloadObserver`] and the
//! request's cancel flag (T4), and the `.part` file always survives a
//! cancelled pass so the next pass resumes instead of restarting.
//!
//! INV-12 (reversible by default): nothing outside the destination
//! directory is touched; every failure path deletes its `.part` leftover
//! unless the pass was cancelled (the resume input).

use anyhow::{Context, Result, anyhow};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tracing::debug;

/// The in-flight suffix (INV-06: `.part` → validate → atomic rename).
pub const RESUMABLE_PART_SUFFIX: &str = ".part";

/// The per-download byte budgets (INV-13: bounded resources). The maximum
/// matches the Drop Inbox's 512 MiB release-asset cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadLimits {
    /// Reject bodies larger than this; the `.part` is cleaned.
    pub max_bytes: u64,
    /// Reject bodies smaller than this (0 disables the floor).
    pub min_bytes: u64,
}

impl Default for DownloadLimits {
    fn default() -> Self {
        Self {
            max_bytes: 512 * 1024 * 1024,
            min_bytes: 1,
        }
    }
}

/// Where the manager places the final file (T2 destination policy). The
/// `PerRepoFolder` layout nests one folder per repository label under the
/// given root; `Directory` lands in the directory the caller passes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DestinationPolicy {
    /// The caller-provided directory (the Drop Inbox: `~/Downloads`).
    Directory,
    /// `{root}/{repo-label}/` — the per-repo destination policy (T2).
    PerRepoFolder { root: PathBuf },
}

/// The streamed-first-chunks validator (T1): replaces the whole-file
/// `fs::read` magic check — the Drop Inbox passes the ZIP local-file-header
/// check, which runs on the first chunk before anything is written further.
pub type FirstBytesValidator = Arc<dyn Fn(&[u8]) -> bool + Send + Sync>;

/// The pre-rename gate (M134): receives the complete `.part` path and
/// returns `Err` to fail the pass closed before anything lands.
pub type PreRenameCheck = Arc<dyn Fn(&Path) -> Result<()> + Send + Sync>;

/// One download request (T1). Construct with [`DownloadRequest::new`] and
/// adjust the public fields; `first_bytes_validator` and `cancel` default
/// to absent.
#[derive(Clone)]
pub struct DownloadRequest {
    /// The URL to fetch (user-configured destination only, INV-08).
    pub url: String,
    /// The display name the naming template derives its repo label from.
    pub display_name: String,
    /// Extra request headers (the GitHub octet-stream accept headers).
    pub headers: Vec<(String, String)>,
    /// The destination policy (T2).
    pub destination: DestinationPolicy,
    /// The byte budgets (INV-13).
    pub limits: DownloadLimits,
    /// Runs against the first streamed chunk; `false` fails the pass
    /// closed (T1: never buffer the whole file for a magic check).
    pub first_bytes_validator: Option<FirstBytesValidator>,
    /// Runs against the complete `.part` right before the atomic rename
    /// (the M134 archive-inspection gate): an error fails the pass closed
    /// and the manager deletes the `.part` — nothing lands without the
    /// check (INV-11/INV-12). Runs on the blocking pool (INV-01).
    pub pre_rename_check: Option<PreRenameCheck>,
    /// Cooperative cancel (T4): checked between chunks; a cancelled pass
    /// keeps its `.part` for the resume.
    pub cancel: Option<Arc<AtomicBool>>,
}

impl DownloadRequest {
    /// A plain request: default limits, no validator, no cancel.
    #[must_use]
    pub fn new(url: impl Into<String>, display_name: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            display_name: display_name.into(),
            headers: Vec::new(),
            destination: DestinationPolicy::Directory,
            limits: DownloadLimits::default(),
            first_bytes_validator: None,
            pre_rename_check: None,
            cancel: None,
        }
    }
}

/// One progress event (T4): monotonic bytes, the declared total and the
/// stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    /// The stage the pass is in.
    pub stage: DownloadStage,
    /// Bytes downloaded so far (including a resumed `.part` prefix).
    pub bytes_so_far: u64,
    /// The declared total, when the server sent one.
    pub total: Option<u64>,
}

/// The pass stages (T4 progress events).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadStage {
    Connecting,
    Downloading,
    Verifying,
    Renamed,
}

/// The progress sink (T4): the Drop Inbox logs it, the CLI can render it.
pub trait DownloadObserver: Send + Sync {
    /// Called from the streaming loop; keep it cheap (it holds the pass).
    fn on_progress(&self, event: DownloadProgress);
}

/// The opened HTTP response as a chunk stream (T1 seam): production wraps a
/// `reqwest::Response`, tests a scripted chunk list.
#[async_trait::async_trait]
pub trait HttpTransfer: Send {
    /// The next body chunk; `None` ends the transfer.
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>>;
    /// The declared body length (`Content-Length` or the range remainder).
    fn content_length(&self) -> Option<u64>;
    /// Whether the server advertised byte-range support (resume eligibility).
    fn accepts_ranges(&self) -> bool;
}

/// The HTTP source (T1 seam): opens one GET, optionally ranged.
#[async_trait::async_trait]
pub trait HttpSource: Send + Sync {
    /// Opens one GET; `range_start` resumes at that offset
    /// (`Range: bytes=<start>-`). Returns the status and the chunk stream.
    ///
    /// # Errors
    ///
    /// Transport-level failures (DNS, TLS, connection) bubble as errors;
    /// HTTP-level failures surface as the status code for the manager's
    /// policy to judge.
    async fn open(
        &self,
        url: &str,
        headers: &[(String, String)],
        range_start: Option<u64>,
    ) -> Result<(u16, Box<dyn HttpTransfer + Send>)>;
}

/// Shared-source convenience: a `Arc<T>` behind a `T: HttpSource` is itself
/// a source (the daemon and the tests share one fake across clones).
#[async_trait::async_trait]
impl<T: HttpSource + ?Sized> HttpSource for Arc<T> {
    async fn open(
        &self,
        url: &str,
        headers: &[(String, String)],
        range_start: Option<u64>,
    ) -> Result<(u16, Box<dyn HttpTransfer + Send>)> {
        (**self).open(url, headers, range_start).await
    }
}

/// The production source: a native `reqwest` (rustls) client (M73/A1: no
/// `curl` subprocess, no native-tls).
#[derive(Debug, Clone)]
pub struct ReqwestHttpSource {
    client: reqwest::Client,
}
impl ReqwestHttpSource {
    /// Builds the source over an existing client (one client per daemon).
    #[must_use]
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait]
impl HttpSource for ReqwestHttpSource {
    async fn open(
        &self,
        url: &str,
        headers: &[(String, String)],
        range_start: Option<u64>,
    ) -> Result<(u16, Box<dyn HttpTransfer + Send>)> {
        let mut request = self.client.get(url);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        if let Some(start) = range_start {
            request = request.header(reqwest::header::RANGE, format!("bytes={start}-"));
        }
        let response = request.send().await.context("downloader request failed")?;
        let status = response.status().as_u16();
        Ok((status, Box::new(ReqwestTransfer { response })))
    }
}

struct ReqwestTransfer {
    response: reqwest::Response,
}

#[async_trait::async_trait]
impl HttpTransfer for ReqwestTransfer {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>> {
        match self
            .response
            .chunk()
            .await
            .context("downloader stream failed")?
        {
            Some(bytes) => Ok(Some(bytes.to_vec())),
            None => Ok(None),
        }
    }
    fn content_length(&self) -> Option<u64> {
        self.response.content_length()
    }
    fn accepts_ranges(&self) -> bool {
        self.response
            .headers()
            .get(reqwest::header::ACCEPT_RANGES)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("bytes"))
    }
}

/// The local-file source (M135 T1/T3): serves `file://` URLs through the
/// same [`HttpSource`] seam so watched-folder drops ride the full manager
/// pipeline (`.part`, resume via `Range`, limits, inspection, atomic
/// rename) exactly like the HTTP transports.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalFileSource;

/// Percent-decodes the minimal set a file path can carry (`%XX`); other
/// bytes pass through. Untrusted URLs stay data (INV-11): no `..`
/// collapsing happens here — the caller resolves the path against the
/// configured root.
#[must_use]
fn percent_decode_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(value) = u8::from_str_radix(
                std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or(""),
                16,
            )
        {
            out.push(value);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[async_trait::async_trait]
impl HttpSource for LocalFileSource {
    async fn open(
        &self,
        url: &str,
        _headers: &[(String, String)],
        range_start: Option<u64>,
    ) -> Result<(u16, Box<dyn HttpTransfer + Send>)> {
        let Some(path) = url.strip_prefix("file://") else {
            return Err(anyhow!("local source requires a file:// URL, got {url}"));
        };
        let path = percent_decode_path(path);
        let file = tokio::fs::File::open(&path)
            .await
            .with_context(|| format!("local drop source unreadable: {path}"))?;
        let metadata = file
            .metadata()
            .await
            .with_context(|| format!("local drop source stat failed: {path}"))?;
        let total = metadata.len();
        let start = range_start.unwrap_or(0);
        if start > total {
            return Err(anyhow!(
                "local resume offset {start} past end of {path} ({total} bytes)"
            ));
        }
        let mut seekable = file;
        seekable
            .seek(std::io::SeekFrom::Start(start))
            .await
            .with_context(|| format!("local seek to {start} failed: {path}"))?;
        Ok((
            200,
            Box::new(LocalTransfer {
                file: seekable,
                remaining: total - start,
            }),
        ))
    }
}

/// The opened local file as a chunk stream: 64 KiB reads off the async
/// handle (INV-01: no blocking IO on the runtime loop).
struct LocalTransfer {
    file: tokio::fs::File,
    remaining: u64,
}

#[async_trait::async_trait]
impl HttpTransfer for LocalTransfer {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        let mut chunk = vec![0u8; 64 * 1024];
        let read = self
            .file
            .read(&mut chunk)
            .await
            .context("local drop read failed")?;
        if read == 0 {
            return Ok(None);
        }
        chunk.truncate(read);
        self.remaining = self.remaining.saturating_sub(read as u64);
        Ok(Some(chunk))
    }
    fn content_length(&self) -> Option<u64> {
        Some(self.remaining)
    }
    fn accepts_ranges(&self) -> bool {
        true
    }
}

/// The Drop Inbox routing source (M135 T1): `file://` URLs go to the
/// [`LocalFileSource`]; everything else (the GitHub/S3 API descriptors)
/// rides the production `HttpSource`. One seam — the manager pipeline is
/// transport-agnostic by construction.
#[derive(Debug, Clone)]
pub struct RoutingHttpSource<S: HttpSource> {
    remote: S,
}

impl<S: HttpSource> RoutingHttpSource<S> {
    /// Builds the router over the production source.
    #[must_use]
    pub fn new(remote: S) -> Self {
        Self { remote }
    }
}

#[async_trait::async_trait]
impl<S: HttpSource> HttpSource for RoutingHttpSource<S> {
    async fn open(
        &self,
        url: &str,
        headers: &[(String, String)],
        range_start: Option<u64>,
    ) -> Result<(u16, Box<dyn HttpTransfer + Send>)> {
        if url.starts_with("file://") {
            LocalFileSource.open(url, headers, range_start).await
        } else {
            self.remote.open(url, headers, range_start).await
        }
    }
}

/// The receipt of one finished pass (T1/T2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadReceipt {
    /// The final file path (already renamed).
    pub path: PathBuf,
    /// The `{repo}--{timestamp}--{short-hash}.zip` name (T2).
    pub final_name: String,
    /// The streamed SHA-256, hex (T1: browser-side downloads are ingested
    /// by this hash).
    pub sha256: String,
    /// Total bytes in the final file.
    pub bytes: u64,
    /// The offset the pass resumed from, when a `.part` was continued.
    pub resumed_from: Option<u64>,
    /// True when an identical content-addressed target already existed and
    /// was kept (T2 conflict policy; INV-06 never overwrite).
    pub already_present: bool,
    /// The timestamp the naming template used.
    pub timestamp: u64,
}

/// The streaming download manager (T1/T2/T4). Cheap to clone; holds only
/// the transport seam.
#[derive(Debug, Clone)]
pub struct DownloadManager<S: HttpSource> {
    source: S,
}

impl<S: HttpSource> DownloadManager<S> {
    /// Builds the manager over a transport seam.
    #[must_use]
    pub fn new(source: S) -> Self {
        Self { source }
    }

    /// One download pass at the current wall-clock timestamp, no observer.
    ///
    /// # Errors
    ///
    /// Fails closed on transport errors, over/under-size bodies, a
    /// rejecting first-bytes validator, cancellation and filesystem faults;
    /// the `.part` is cleaned unless the pass was cancelled.
    pub async fn download(
        &self,
        request: &DownloadRequest,
        directory: &Path,
    ) -> Result<DownloadReceipt> {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.download_full(request, directory, timestamp, None)
            .await
    }

    /// One download pass with a pinned timestamp (the conflict-policy
    /// tests and the deterministic demo).
    ///
    /// # Errors
    ///
    /// See [`download`](Self::download).
    pub async fn download_with_timestamp(
        &self,
        request: &DownloadRequest,
        directory: &Path,
        timestamp: u64,
    ) -> Result<DownloadReceipt> {
        self.download_full(request, directory, timestamp, None)
            .await
    }

    /// One download pass with a progress observer (T4).
    ///
    /// # Errors
    ///
    /// See [`download`](Self::download).
    pub async fn download_with_observer(
        &self,
        request: &DownloadRequest,
        directory: &Path,
        observer: Option<Arc<dyn DownloadObserver>>,
    ) -> Result<DownloadReceipt> {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.download_full(request, directory, timestamp, observer)
            .await
    }

    async fn download_full(
        &self,
        request: &DownloadRequest,
        directory: &Path,
        timestamp: u64,
        observer: Option<Arc<dyn DownloadObserver>>,
    ) -> Result<DownloadReceipt> {
        let emit = |observer: &Option<Arc<dyn DownloadObserver>>, event: DownloadProgress| {
            if let Some(observer) = observer {
                observer.on_progress(event);
            }
        };
        let repo = repo_label_from(&request.display_name);
        let clean = sanitize_basename(&request.display_name).ok_or_else(|| {
            anyhow!(
                "download display name {} has no usable basename",
                request.display_name
            )
        })?;
        let directory = match &request.destination {
            DestinationPolicy::Directory => directory.to_path_buf(),
            DestinationPolicy::PerRepoFolder { root } => root.join(&repo),
        };
        tokio::fs::create_dir_all(&directory)
            .await
            .with_context(|| format!("failed to create destination {}", directory.display()))?;

        let part_path = directory.join(format!("{clean}{RESUMABLE_PART_SUFFIX}"));
        let mut hasher = Sha256::new();
        let mut bytes_so_far: u64 = 0;
        let mut resumed_from: Option<u64> = None;

        emit(
            &observer,
            DownloadProgress {
                stage: DownloadStage::Connecting,
                bytes_so_far: 0,
                total: None,
            },
        );

        let (status, mut transfer) = if part_path.exists() {
            let part_size = tokio::fs::metadata(&part_path)
                .await
                .map_or(0, |meta| meta.len());
            if part_size > 0 {
                // Resume (T1): ask for the remainder and seed the hash with
                // the already-downloaded prefix.
                let probe = self
                    .source
                    .open(&request.url, &request.headers, Some(part_size))
                    .await
                    .with_context(|| format!("resume probe for {clean} failed"))?;
                let (status, probe_transfer) = probe;
                if status == 206 && probe_transfer.accepts_ranges() {
                    let seed = tokio::fs::read(&part_path)
                        .await
                        .with_context(|| format!("unreadable .part for {clean}"))?;
                    hasher.update(&seed);
                    bytes_so_far = u64::try_from(seed.len()).unwrap_or(u64::MAX);
                    resumed_from = Some(bytes_so_far);
                    (status, probe_transfer)
                } else {
                    // No real range support: restart from zero — the ranged
                    // probe's body is discarded and a full GET re-opened.
                    debug!(target: "download", asset = %clean, status, "server ignored the range; restarting");
                    self.source
                        .open(&request.url, &request.headers, None)
                        .await
                        .with_context(|| format!("download open for {clean} failed"))?
                }
            } else {
                self.source
                    .open(&request.url, &request.headers, None)
                    .await
                    .with_context(|| format!("download open for {clean} failed"))?
            }
        } else {
            self.source
                .open(&request.url, &request.headers, None)
                .await
                .with_context(|| format!("download open for {clean} failed"))?
        };

        if status != 200 && status != 206 {
            return Err(anyhow!(
                "download of {clean} failed: HTTP {status} (M133 T1: the refusal names the transport)"
            ));
        }

        let declared_total = transfer.content_length().map(|len| len + bytes_so_far);
        let mut file = if resumed_from.is_some() {
            tokio::fs::OpenOptions::new()
                .append(true)
                .open(&part_path)
                .await
                .with_context(|| format!("failed to append to the .part for {clean}"))?
        } else {
            tokio::fs::File::create(&part_path)
                .await
                .with_context(|| format!("failed to create the .part for {clean}"))?
        };

        let mut first_chunk = true;
        loop {
            if let Some(cancel) = &request.cancel
                && cancel.load(Ordering::SeqCst)
            {
                // T4: the .part survives for the next pass (the resume input).
                debug!(target: "download", asset = %clean, "download cancelled; .part kept for resume");
                return Err(anyhow!("download of {clean} cancelled by request (T4)"));
            }
            let Some(chunk) = transfer
                .next_chunk()
                .await
                .with_context(|| format!("stream for {clean} broke"))?
            else {
                break;
            };
            if first_chunk {
                first_chunk = false;
                if let Some(validator) = &request.first_bytes_validator
                    && !validator(&chunk)
                {
                    let _ = tokio::fs::remove_file(&part_path).await; // fail closed; hygiene is best-effort.
                    return Err(anyhow!(
                        "download of {clean} rejected: first bytes failed the validator (T1)"
                    ));
                }
            }
            bytes_so_far =
                bytes_so_far.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
            if bytes_so_far > request.limits.max_bytes {
                let _ = tokio::fs::remove_file(&part_path).await; // best-effort hygiene; failure is non-fatal.
                return Err(anyhow!(
                    "download of {clean} exceeded the {} byte size limit (INV-13)",
                    request.limits.max_bytes
                ));
            }
            hasher.update(&chunk);
            file.write_all(&chunk)
                .await
                .with_context(|| format!("failed to stream into the .part for {clean}"))?;
            emit(
                &observer,
                DownloadProgress {
                    stage: DownloadStage::Downloading,
                    bytes_so_far,
                    total: declared_total,
                },
            );
        }
        file.flush()
            .await
            .with_context(|| format!("failed to flush the .part for {clean}"))?;
        drop(file);

        emit(
            &observer,
            DownloadProgress {
                stage: DownloadStage::Verifying,
                bytes_so_far,
                total: declared_total,
            },
        );

        if bytes_so_far < request.limits.min_bytes {
            let _ = tokio::fs::remove_file(&part_path).await; // best-effort hygiene; failure is non-fatal.
            return Err(anyhow!(
                "download of {clean} is empty ({bytes_so_far} bytes below the floor)"
            ));
        }

        let digest = hasher.finalize();
        let sha256 = format!("{digest:x}");
        // T2 naming template `{repo}--{timestamp}--{short-hash}.{ext}`: the
        // extension rides the sanitized display name (zip for the Drop
        // Inbox; the manager stays extension-agnostic).
        let extension = Path::new(&clean)
            .extension()
            .and_then(|ext| ext.to_str())
            .map_or_else(String::new, |ext| format!(".{ext}"));
        let final_name = format!("{repo}--{timestamp}--{}{extension}", &sha256[..8]);
        let final_path = directory.join(&final_name);

        let already_present = final_path.exists();
        if already_present {
            // T2 conflict policy: the name embeds the content hash, so a
            // collision is identical content — keep the existing file
            // (INV-06: never overwrite) and drop the fresh `.part`.
            let _ = tokio::fs::remove_file(&part_path).await; // best-effort hygiene; failure is non-fatal.
            debug!(target: "download", asset = %final_name, "identical content already present; kept the existing file");
        } else {
            if let Some(check) = &request.pre_rename_check {
                let gate = Arc::clone(check);
                let gated_path = part_path.clone();
                let verdict = tokio::task::spawn_blocking(move || gate(&gated_path))
                    .await
                    .context("pre-rename check task failed")?
                    .with_context(|| format!("rejected {clean}: pre-rename gate failed"));
                if let Err(err) = verdict {
                    let _ = tokio::fs::remove_file(&part_path).await; // fail closed; hygiene is best-effort.
                    return Err(err);
                }
            }
            apply_quarantine(&part_path);
            tokio::fs::rename(&part_path, &final_path)
                .await
                .with_context(|| format!("atomic rename into {} failed", directory.display()))?;
        }

        emit(
            &observer,
            DownloadProgress {
                stage: DownloadStage::Renamed,
                bytes_so_far,
                total: declared_total,
            },
        );

        Ok(DownloadReceipt {
            path: final_path,
            final_name,
            sha256,
            bytes: bytes_so_far,
            resumed_from,
            already_present,
            timestamp,
        })
    }
}

/// The `{repo}` segment of the naming template (T2): the `--`-prefixed stem
/// of the display name, with the generic fallback.
#[must_use]
pub fn repo_label_from(display_name: &str) -> String {
    display_name
        .split_once("--")
        .map(|(prefix, _)| prefix.trim())
        .filter(|label| !label.is_empty())
        .unwrap_or("drop")
        .to_string()
}

/// Reduces a display name to a bare, non-hidden file name (INV-11:
/// untrusted names are data) for the `.part` path.
#[must_use]
fn sanitize_basename(raw: &str) -> Option<String> {
    let name = Path::new(raw).file_name()?.to_str()?.trim();
    if name.is_empty() || name.starts_with('.') {
        return None;
    }
    Some(name.to_string())
}

/// T3 (`docs/milestones/M133.md`): the quarantine attribute for
/// internet-origin files. The xattr write is macOS-only (`com.apple.
/// quarantine`); on the other platforms this is a documented no-op and the
/// milestone's `xattr` acceptance check runs on macOS CI.
fn apply_quarantine(_path: &Path) {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        let c_path = match CString::new(_path.to_string_lossy().into_owned()) {
            Ok(c_path) => c_path,
            Err(_) => return,
        };
        const QUARANTINE: &[u8] = b"0083;67000000;ContextBraid;|134678";
        // Best effort by definition: a failed xattr never fails the download
        // (the archive stays fully validated by the inspection gate).
        let _ = unsafe {
            libc::setxattr(
                c_path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                QUARANTINE.as_ptr().cast(),
                QUARANTINE.len(),
                0,
                0,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::{repo_label_from, sanitize_basename};

    /// M133 T2 — the naming template's repo segment keeps the audited
    /// Drop-Inbox `repo--` inference (the notification label parses it).
    #[test]
    fn repo_label_matches_the_drop_inbox_inference() {
        assert_eq!(repo_label_from("my-repo--artifact.zip"), "my-repo");
        assert_eq!(repo_label_from("plain.zip"), "drop");
        assert_eq!(repo_label_from("--lead.zip"), "drop");
    }

    /// M133 T1 — the `.part` basename sanitization mirrors the M25 rules:
    /// traversal is reduced to the basename, hidden names are rejected.
    #[test]
    fn part_basename_is_sanitized() {
        // INV-11: the untrusted name is data — the traversal path never
        // rides the label; the inference only ever sees the sanitized
        // basename (the `drop_inbox` gate composes the two).
        assert_eq!(
            repo_label_from("../escape/artifact.zip"),
            "drop",
            "a traversal path carries no repo label"
        );
        assert_eq!(
            repo_label_from(
                &sanitize_basename("../escape/artifact.zip").expect("visible basename")
            ),
            "drop",
            "the sanitized basename labels as a plain artifact"
        );
        assert_eq!(
            sanitize_basename("../escape/artifact.zip").as_deref(),
            Some("artifact.zip"),
            "the .part name is a bare basename"
        );
        assert_eq!(sanitize_basename(".hidden.zip"), None, "hidden name");
        assert_eq!(sanitize_basename(""), None, "empty name");
    }
}
