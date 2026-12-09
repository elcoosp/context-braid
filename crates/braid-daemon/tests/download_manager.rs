//! M133 T1 (`docs/milestones/M133.md`) — the daemon-side download manager:
//!
//! > **T1.** Daemon-side downloader (reqwest) with streaming to `.part`,
//! > resume, size limits, SHA-256, atomic rename; browser-side downloads are
//! > reported and ingested by hash.
//!
//! The HTTP transport is a seam ([`HttpSource`]): production wires reqwest,
//! these tests drive an in-memory fake (M24 discipline — deterministic, no
//! network, no sleeps). The quarantine attribute (T3) is macOS-only and
//! therefore exercised by the compile-time cfg, not here (Linux subset of
//! the milestone verification plan).

use braid_daemon::download::{
    DestinationPolicy, DownloadLimits, DownloadManager, DownloadRequest, HttpSource,
    RESUMABLE_PART_SUFFIX,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::Mutex as AsyncMutex;

/// The in-memory HTTP source (M24): serves one fixed payload, records every
/// requested Range start so the resume behaviour is observable, and can
/// advertise (or not) byte-range support.
struct FakeSource {
    payload: Vec<u8>,
    accepts_ranges: bool,
    range_starts: AsyncMutex<Vec<u64>>,
    calls: AtomicUsize,
}

impl FakeSource {
    fn new(payload: Vec<u8>, accepts_ranges: bool) -> Arc<Self> {
        Arc::new(Self {
            payload,
            accepts_ranges,
            range_starts: AsyncMutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
        })
    }
}

#[async_trait::async_trait]
impl HttpSource for FakeSource {
    async fn open(
        &self,
        _url: &str,
        _headers: &[(String, String)],
        range_start: Option<u64>,
    ) -> anyhow::Result<(u16, Box<dyn braid_daemon::download::HttpTransfer + Send>)> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.range_starts
            .lock()
            .await
            .push(range_start.unwrap_or(0));
        let start = usize::try_from(range_start.unwrap_or(0)).unwrap_or(self.payload.len());
        let body = self.payload.get(start..).unwrap_or(&[]).to_vec();
        let total = u64::try_from(self.payload.len()).unwrap_or(u64::MAX);
        let transfer = FakeTransfer {
            chunks: body.chunks(1024).map(<[u8]>::to_vec).collect(),
            content_length: if self.accepts_ranges && range_start.is_some() {
                Some(total - range_start.unwrap_or(0))
            } else {
                Some(total)
            },
            accepts_ranges: self.accepts_ranges,
        };
        Ok((206, Box::new(transfer)))
    }
}

struct FakeTransfer {
    chunks: Vec<Vec<u8>>,
    content_length: Option<u64>,
    accepts_ranges: bool,
}

#[async_trait::async_trait]
impl braid_daemon::download::HttpTransfer for FakeTransfer {
    async fn next_chunk(&mut self) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(if self.chunks.is_empty() {
            None
        } else {
            Some(self.chunks.remove(0))
        })
    }
    fn content_length(&self) -> Option<u64> {
        self.content_length
    }
    fn accepts_ranges(&self) -> bool {
        self.accepts_ranges
    }
}

fn request(display_name: &str) -> DownloadRequest {
    let mut req = DownloadRequest::new(
        "https://assets.example.test/repo-main/task.zip",
        display_name,
    );
    req.destination = DestinationPolicy::Directory;
    req
}

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!(
        "braid-m133-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

const PAYLOAD: &[u8] = b"PK\x03\x04fake-zip-payload-for-the-download-manager-tests-0123456789";

struct CancellingSource {
    inner: Arc<FakeSource>,
    cancel: Arc<AtomicBool>,
}
#[async_trait::async_trait]
impl HttpSource for CancellingSource {
    async fn open(
        &self,
        url: &str,
        headers: &[(String, String)],
        range_start: Option<u64>,
    ) -> anyhow::Result<(u16, Box<dyn braid_daemon::download::HttpTransfer + Send>)> {
        let (status, transfer) = self.inner.open(url, headers, range_start).await?;
        Ok((
            status,
            Box::new(CancelAfterFirst {
                inner: transfer,
                cancel: Arc::clone(&self.cancel),
            }),
        ))
    }
}
struct CancelAfterFirst {
    inner: Box<dyn braid_daemon::download::HttpTransfer + Send>,
    cancel: Arc<AtomicBool>,
}
#[async_trait::async_trait]
impl braid_daemon::download::HttpTransfer for CancelAfterFirst {
    async fn next_chunk(&mut self) -> anyhow::Result<Option<Vec<u8>>> {
        let chunk = self.inner.next_chunk().await?;
        if chunk.is_some() {
            self.cancel.store(true, Ordering::SeqCst);
        }
        Ok(chunk)
    }
    fn content_length(&self) -> Option<u64> {
        self.inner.content_length()
    }
    fn accepts_ranges(&self) -> bool {
        self.inner.accepts_ranges()
    }
}

#[tokio::test]
async fn streams_to_part_then_atomic_rename_with_sha256() -> anyhow::Result<()> {
    let dir = temp_dir("rename")?;
    let manager = DownloadManager::new(FakeSource::new(PAYLOAD.to_vec(), true));
    let receipt = manager
        .download(&request("repo-main--artifact.zip"), &dir)
        .await?;

    assert!(receipt.path.is_file(), "the final file exists");
    assert_eq!(receipt.bytes, PAYLOAD.len() as u64);
    assert_eq!(
        receipt.sha256,
        {
            use sha2::{Digest, Sha256};
            let mut hasher = Sha256::new();
            hasher.update(PAYLOAD);
            format!("{:x}", hasher.finalize())
        },
        "the receipt carries the streamed SHA-256 (T1)"
    );
    assert!(
        !dir.join(format!("{}{RESUMABLE_PART_SUFFIX}", receipt.final_name))
            .exists(),
        "the .part file is gone after the atomic rename"
    );
    assert_eq!(
        std::fs::read(&receipt.path)?,
        PAYLOAD,
        "the bytes survived the stream + rename"
    );
    assert_eq!(receipt.resumed_from, None);
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[tokio::test]
async fn resumes_a_partial_download_via_range() -> anyhow::Result<()> {
    let dir = temp_dir("resume")?;
    // Simulate an interrupted pass: the first half landed in `.part`.
    let half = PAYLOAD.len() / 2;
    let part = dir.join(format!("repo-main--artifact.zip{RESUMABLE_PART_SUFFIX}"));
    std::fs::write(&part, &PAYLOAD[..half])?;

    let source = FakeSource::new(PAYLOAD.to_vec(), true);
    let manager = DownloadManager::new(Arc::clone(&source));
    let receipt = manager
        .download(&request("repo-main--artifact.zip"), &dir)
        .await?;

    assert_eq!(receipt.resumed_from, Some(half as u64), "the pass resumed");
    let starts = source.range_starts.lock().await;
    assert_eq!(
        starts.as_slice(),
        &[half as u64],
        "exactly one ranged GET at the .part offset"
    );
    assert_eq!(std::fs::read(&receipt.path)?, PAYLOAD, "joined content");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[tokio::test]
async fn without_range_support_the_download_restarts() -> anyhow::Result<()> {
    let dir = temp_dir("norestart")?;
    let part = dir.join(format!("repo-main--artifact.zip{RESUMABLE_PART_SUFFIX}"));
    std::fs::write(&part, b"stale")?;

    let source = FakeSource::new(PAYLOAD.to_vec(), false);
    let manager = DownloadManager::new(source);
    let receipt = manager
        .download(&request("repo-main--artifact.zip"), &dir)
        .await?;
    assert_eq!(
        receipt.resumed_from, None,
        "no resume without Accept-Ranges"
    );
    assert_eq!(std::fs::read(&receipt.path)?, PAYLOAD);
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[tokio::test]
async fn size_limit_fails_closed_and_cleans_the_part() -> anyhow::Result<()> {
    let dir = temp_dir("limit")?;
    let manager = DownloadManager::new(FakeSource::new(PAYLOAD.to_vec(), true));
    let mut req = request("repo-main--artifact.zip");
    req.limits = DownloadLimits {
        max_bytes: 8,
        ..DownloadLimits::default()
    };
    let err = manager
        .download(&req, &dir)
        .await
        .expect_err("over-limit downloads fail closed (INV-13)");
    assert!(
        err.to_string().contains("size limit"),
        "the refusal states why: {err}"
    );
    let leftovers: Vec<_> = std::fs::read_dir(&dir)?.filter_map(Result::ok).collect();
    assert!(leftovers.is_empty(), "the .part is cleaned: {leftovers:?}");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[tokio::test]
async fn first_bytes_validator_rejects_without_reading_whole_file() -> anyhow::Result<()> {
    let dir = temp_dir("magic")?;
    // M133 T1: the whole-file `fs::read` magic check is gone — the manager
    // validates the FIRST streamed chunk instead (never buffers the file).
    let manager = DownloadManager::new(FakeSource::new(b"<html>not a zip</html>".to_vec(), true));
    let mut req = request("repo-main--artifact.zip");
    req.first_bytes_validator = Some(Arc::new(|first: &[u8]| first.starts_with(b"PK\x03\x04")));
    let err = manager
        .download(&req, &dir)
        .await
        .expect_err("a non-zip payload fails closed");
    assert!(
        err.to_string().contains("first bytes"),
        "the refusal names the validator: {err}"
    );
    assert!(std::fs::read_dir(&dir)?.next().is_none(), "no leftovers");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[tokio::test]
async fn naming_template_places_repo_timestamp_and_short_hash() -> anyhow::Result<()> {
    let dir = temp_dir("naming")?;
    let manager = DownloadManager::new(FakeSource::new(PAYLOAD.to_vec(), true));
    let receipt = manager
        .download(&request("repo-main--artifact.zip"), &dir)
        .await?;
    let name = receipt.final_name.clone();
    assert!(
        name.starts_with("repo-main--"),
        "the repo segment of the template: {name}"
    );
    assert!(
        std::path::Path::new(&name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip")),
        "the extension is kept: {name}"
    );
    assert_eq!(
        name.matches("--").count(),
        2,
        "repo--timestamp--short-hash template: {name}"
    );
    let short = name
        .trim_end_matches(".zip")
        .rsplit("--")
        .next()
        .unwrap_or_default();
    assert_eq!(short.len(), 8, "the short hash is the hash prefix: {name}");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[tokio::test]
async fn same_content_same_timestamp_reports_already_present_without_overwriting()
-> anyhow::Result<()> {
    let dir = temp_dir("conflict")?;
    let source = FakeSource::new(PAYLOAD.to_vec(), true);
    let manager = DownloadManager::new(Arc::clone(&source));
    let first = manager
        .download_with_timestamp(&request("repo-main--artifact.zip"), &dir, 1_700_000_000)
        .await?;
    let second = manager
        .download_with_timestamp(&request("repo-main--artifact.zip"), &dir, 1_700_000_500)
        .await?;
    assert!(
        !second.already_present,
        "a different timestamp name means no collision"
    );
    assert_ne!(first.final_name, second.final_name);

    // The content-addressed conflict policy (T2): the template reproduces
    // the first name when the timestamp is pinned — identical target name
    // means identical content (SHA-256 naming), so the existing file wins
    // and the receipt reports it (INV-06: never overwrite).
    let pinned = manager
        .download_with_timestamp(&request("repo-main--artifact.zip"), &dir, first.timestamp)
        .await?;
    assert!(pinned.already_present, "the collision is reported");
    assert_eq!(pinned.path, first.path, "the existing file wins");
    assert_eq!(std::fs::read(&first.path)?, PAYLOAD, "not overwritten");
    assert_eq!(
        source.calls.load(Ordering::SeqCst),
        3,
        "the hash is only known after the stream"
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[tokio::test]
async fn cancel_keeps_the_part_for_the_next_pass() -> anyhow::Result<()> {
    use std::sync::atomic::AtomicBool;
    let dir = temp_dir("cancel")?;
    let cancel = Arc::new(AtomicBool::new(false));
    let source = Arc::new(FakeSource::new(PAYLOAD.to_vec(), true));
    let manager = DownloadManager::new(CancellingSource {
        inner: Arc::clone(&source),
        cancel: Arc::clone(&cancel),
    });
    let mut req = request("repo-main--artifact.zip");
    req.cancel = Some(Arc::clone(&cancel));
    let err = manager
        .download(&req, &dir)
        .await
        .expect_err("a cancelled pass fails with the cancel reason");
    assert!(err.to_string().contains("cancelled"), "honest state: {err}");
    let part = dir.join(format!("repo-main--artifact.zip{RESUMABLE_PART_SUFFIX}"));
    assert!(
        part.is_file(),
        "the .part survives for the resume pass (T1)"
    );
    // The next pass completes the transfer.
    let finisher = DownloadManager::new(FakeSource::new(PAYLOAD.to_vec(), true));
    let receipt = finisher
        .download(&request("repo-main--artifact.zip"), &dir)
        .await?;
    assert!(
        receipt.resumed_from.is_some(),
        "the pass resumed from the .part"
    );
    assert_eq!(std::fs::read(&receipt.path)?, PAYLOAD);
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

#[tokio::test]
async fn progress_events_are_monotonic_and_total_backed() -> anyhow::Result<()> {
    use braid_daemon::download::{DownloadObserver, DownloadProgress, DownloadStage};
    #[derive(Default)]
    struct Recorder {
        events: std::sync::Mutex<Vec<DownloadProgress>>,
    }
    impl DownloadObserver for Recorder {
        fn on_progress(&self, event: DownloadProgress) {
            self.events.lock().expect("test recorder").push(event);
        }
    }
    let dir = temp_dir("progress")?;
    let manager = DownloadManager::new(FakeSource::new(PAYLOAD.to_vec(), true));
    let observer = Arc::new(Recorder::default());
    let observer_any: Arc<dyn braid_daemon::download::DownloadObserver> = observer.clone();
    manager
        .download_with_observer(
            &request("repo-main--artifact.zip"),
            &dir,
            Some(observer_any),
        )
        .await?;
    let events = observer.events.lock().expect("test recorder").clone();
    assert!(
        events
            .iter()
            .any(|event| event.stage == DownloadStage::Downloading),
        "downloading events are emitted (T4)"
    );
    assert!(
        events
            .last()
            .is_some_and(|event| event.stage == DownloadStage::Renamed),
        "the terminal event reports the rename"
    );
    let mut last = 0u64;
    for event in &events {
        assert!(event.bytes_so_far >= last, "progress never goes backwards");
        last = event.bytes_so_far;
    }
    assert!(
        events
            .iter()
            .filter(|event| event.stage != braid_daemon::download::DownloadStage::Connecting)
            .all(|event| event.total.is_some()),
        "totals ride along once the server declared them (T4)"
    );
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
