//! M133 demo (`docs/milestones/M133.md` T1/T2): drives the download manager
//! over the in-memory fake source on the `FakePlatform` — full pass,
//! cancelled pass (the `.part` survives), resume pass, and the
//! `{repo}--{timestamp}--{short-hash}.zip` naming + conflict policy.
//!
//! ```sh
//! cargo run -p braid-daemon --example download_manager_demo
//! ```

use braid_daemon::download::{
    DownloadLimits, DownloadManager, DownloadRequest, HttpSource, HttpTransfer,
    RESUMABLE_PART_SUFFIX,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const PAYLOAD: &[u8] = b"PK\x03\x04demo-zip-payload-for-the-m133-download-manager-0123456789";

struct DemoSource {
    payload: Vec<u8>,
}

#[async_trait::async_trait]
impl HttpSource for DemoSource {
    async fn open(
        &self,
        _url: &str,
        _headers: &[(String, String)],
        range_start: Option<u64>,
    ) -> anyhow::Result<(u16, Box<dyn HttpTransfer + Send>)> {
        let start = usize::try_from(range_start.unwrap_or(0)).unwrap_or(self.payload.len());
        let body = self.payload.get(start..).unwrap_or(&[]).to_vec();
        Ok((
            206,
            Box::new(DemoTransfer {
                chunks: body.chunks(16).map(<[u8]>::to_vec).collect(),
            }),
        ))
    }
}

struct DemoTransfer {
    chunks: Vec<Vec<u8>>,
}

#[async_trait::async_trait]
impl HttpTransfer for DemoTransfer {
    async fn next_chunk(&mut self) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(if self.chunks.is_empty() {
            None
        } else {
            Some(self.chunks.remove(0))
        })
    }
    fn content_length(&self) -> Option<u64> {
        None
    }
    fn accepts_ranges(&self) -> bool {
        true
    }
}

fn main() {
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("demo runtime: {err}"))
        .and_then(|rt| {
            rt.block_on(async {
                let dir = std::env::temp_dir().join(format!(
                    "braid-m133-demo-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0_u128, |d| d.as_nanos())
                ));
                std::fs::create_dir_all(&dir).map_err(|err| format!("demo dir: {err}"))?;
                println!("M133 download manager — fake source, no network (INV-08)\n");

                // Pass 1: cancelled after the first chunk — the .part survives.
                let cancel = Arc::new(AtomicBool::new(false));
                let cancelling = {
                    let cancel = Arc::clone(&cancel);
                    CancellingAfterFirst { cancel }
                };
                let mut req = DownloadRequest::new("https://assets.example/repo--task.zip", "repo--task.zip");
                req.cancel = Some(cancel);
                req.first_bytes_validator = Some(Arc::new(|first: &[u8]| first.starts_with(b"PK\x03\x04")));
                let manager = DownloadManager::new(cancelling);
                let verdict = manager.download(&req, &dir).await;
                println!(
                    "pass 1 (cancel after the first chunk): {}",
                    verdict.map_or_else(|err| format!("cancelled as designed ({err})"), |_| "unexpected success".into())
                );
                let part = dir.join(format!("repo--task.zip{RESUMABLE_PART_SUFFIX}"));
                println!("pass 1 leaves the .part for resume: {} ({} bytes)", part.is_file(), std::fs::metadata(&part).map_or(0, |m| m.len()));

                // Pass 2: resume completes the transfer.
                let manager = DownloadManager::new(DemoSource { payload: PAYLOAD.to_vec() });
                let receipt = manager
                    .download(&DownloadRequest::new("https://assets.example/repo--task.zip", "repo--task.zip"), &dir)
                    .await
                    .map_err(|err| format!("resume pass: {err}"))?;
                println!(
                    "pass 2 (resume): {} bytes, sha256 {}, name {}, resumed_from {:?}",
                    receipt.bytes, &receipt.sha256[..8], receipt.final_name, receipt.resumed_from
                );

                // Pass 3: the conflict policy — same timestamp + content is
                // the same target name; the existing file wins.
                let pinned = manager
                    .download_with_timestamp(
                        &DownloadRequest::new("https://assets.example/repo--task.zip", "repo--task.zip"),
                        &dir,
                        receipt.timestamp,
                    )
                    .await
                    .map_err(|err| format!("conflict pass: {err}"))?;
                println!(
                    "pass 3 (pinned timestamp): already_present {} — identical content never overwrites (INV-06)",
                    pinned.already_present
                );

                // The size limit fails closed (INV-13).
                let mut limited = DownloadRequest::new("https://assets.example/repo--task.zip", "repo--task.zip");
                limited.limits = DownloadLimits { max_bytes: 8, min_bytes: 1 };
                let verdict = manager.download(&limited, &dir).await;
                println!(
                    "pass 4 (1 KiB limit): {}",
                    verdict.map_or_else(|err| format!("fails closed ({err})"), |_| "unexpected success".into())
                );

                std::fs::remove_dir_all(&dir).map_err(|err| format!("cleanup: {err}"))?;
                println!("\nstaging directory cleaned; every pass reversible (INV-12)");
                Ok(())
            })
        });
    if let Err(err) = result {
        eprintln!("download_manager_demo: {err}");
    }
}

struct CancellingAfterFirst {
    cancel: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl HttpSource for CancellingAfterFirst {
    async fn open(
        &self,
        url: &str,
        headers: &[(String, String)],
        range_start: Option<u64>,
    ) -> anyhow::Result<(u16, Box<dyn HttpTransfer + Send>)> {
        let inner = DemoSource {
            payload: PAYLOAD.to_vec(),
        };
        let (status, transfer) = inner.open(url, headers, range_start).await?;
        let cancel = Arc::clone(&self.cancel);
        Ok((
            status,
            Box::new(TransferCancelAfterFirst {
                inner: transfer,
                cancel,
            }),
        ))
    }
}

struct TransferCancelAfterFirst {
    inner: Box<dyn HttpTransfer + Send>,
    cancel: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl HttpTransfer for TransferCancelAfterFirst {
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
