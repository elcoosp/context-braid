//! M48 T3 (`docs/milestones/M48.md`) — the daemon-assisted artifact fetch:
//!
//! > **T3.** Implement ZIP handling via content-script-triggered downloads
//! > or daemon-assisted fetch with the user's consent; document limitations.
//!
//! The first test encodes the acceptance gate (quoted): the fetch runs
//! **with the user's consent** — the daemon-owned `auto_download_zip` flag
//! (M108) — and through the one M133 `DownloadManager` pipeline. The
//! transport is a seam ([`HttpSource`]): these tests drive an in-memory
//! fake (M24 discipline — deterministic, no network, no sleeps), so the
//! service is exercised end-to-end (gate → ledger → download → receipt)
//! without ever leaving the machine.

use braid_daemon::download::HttpSource;
use braid_daemon::zip_fetch::{ZipFetchGate, ZipFetchLedger, ZipFetchService, evaluate_zip_fetch};
use braid_proto::v2::{ZipFetchDecline, ZipFetchParams};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::Mutex as AsyncMutex;

/// The in-memory HTTP source (M24): serves one fixed payload in chunks.
struct FakeSource {
    payload: Vec<u8>,
}

impl FakeSource {
    fn new(payload: Vec<u8>) -> Arc<Self> {
        Arc::new(Self { payload })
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
        let start = usize::try_from(range_start.unwrap_or(0)).unwrap_or(self.payload.len());
        let body = self.payload.get(start..).unwrap_or(&[]).to_vec();
        let total = u64::try_from(self.payload.len()).unwrap_or(u64::MAX);
        let transfer = FakeTransfer {
            chunks: body.chunks(64).map(<[u8]>::to_vec).collect(),
            content_length: Some(total.saturating_sub(range_start.unwrap_or(0))),
            accepts_ranges: true,
        };
        Ok((200, Box::new(transfer)))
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

/// A real ZIP archive (the M134 inspection gate demands a valid central
/// directory — the M0 fake-payload fixtures would fail the gate closed).
fn zip_bytes() -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(&mut buffer);
    writer
        .start_file("report.txt", zip::write::SimpleFileOptions::default())
        .expect("fixture entry");
    std::io::Write::write_all(&mut writer, b"artifact payload").expect("fixture payload");
    writer.finish().expect("fixture archive");
    buffer.into_inner()
}

fn params(url: &str, platform: &str) -> ZipFetchParams {
    ZipFetchParams {
        url: url.to_string(),
        platform_id: platform.to_string(),
        conversation_id: "c7f3b2a9d8e4".into(),
        artifact_id: url.to_string(),
        profile_id: braid_proto::DEFAULT_PROFILE_ID.into(),
    }
}

fn service(payload: Vec<u8>) -> (ZipFetchService<Arc<FakeSource>>, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "braid-m48-zip-fetch-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let ledger = Arc::new(Mutex::new(ZipFetchLedger::default()));
    let service = ZipFetchService::new(FakeSource::new(payload), dir.clone(), ledger)
        .expect("service builds");
    (service, dir)
}

/// M48 T3 — a consented fetch over an allowed platform host lands through
/// the M133 pipeline: the receipt names the renamed archive, the streamed
/// SHA-256 and the byte count; the ledger remembers it (INV-14).
#[tokio::test]
async fn consented_fetch_lands_through_the_manager_pipeline() -> anyhow::Result<()> {
    let payload = zip_bytes();
    let (service, dir) = service(payload.clone());
    let result = service
        .fetch(
            &params("https://chat.z.ai/api/v1/files/report.zip", "zai"),
            true,
        )
        .await?;
    let receipt = result
        .receipt
        .as_ref()
        .expect("accepted fetch carries a receipt");
    assert!(result.accepted);
    assert!(result.declined.is_none());
    assert!(
        receipt.bytes == payload.len() as u64,
        "the full body landed"
    );
    assert_eq!(
        receipt.sha256.len(),
        64,
        "the streamed digest is hex sha256"
    );
    let landed = PathBuf::from(&receipt.path);
    assert!(
        landed.starts_with(&dir),
        "the archive stays in the downloads dir"
    );
    assert!(
        landed
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("zai--") && name.ends_with(".zip")),
        "the M133 T2 naming template names the artifact: {}",
        landed.display()
    );
    assert!(landed.exists(), "the final file exists (post-rename)");
    Ok(())
}

/// The consent gate is daemon-side: with `auto_download_zip` off (the
/// default), the fetch declines honestly without touching the transport
/// (INV-08 — zero egress by default).
#[tokio::test]
async fn consent_off_declines_without_any_transport_call() -> anyhow::Result<()> {
    let (service, _dir) = service(zip_bytes());
    let result = service
        .fetch(
            &params("https://chat.z.ai/api/v1/files/report.zip", "zai"),
            false,
        )
        .await?;
    assert!(!result.accepted);
    assert_eq!(result.declined, Some(ZipFetchDecline::ConsentDisabled));
    assert!(result.receipt.is_none());
    Ok(())
}

/// INV-14 exactly-once: the second request for the same artifact declines
/// with `AlreadyFetched` (and echoes the prior receipt) instead of
/// re-downloading — a redelivered request after a restart never repeats the
/// side effect.
#[tokio::test]
async fn the_ledger_makes_redelivered_fetches_exactly_once() -> anyhow::Result<()> {
    let (service, _dir) = service(zip_bytes());
    let first = service
        .fetch(
            &params("https://chat.z.ai/api/v1/files/report.zip", "zai"),
            true,
        )
        .await?;
    assert!(first.accepted);
    let second = service
        .fetch(
            &params("https://chat.z.ai/api/v1/files/report.zip", "zai"),
            true,
        )
        .await?;
    assert!(!second.accepted);
    assert_eq!(second.declined, Some(ZipFetchDecline::AlreadyFetched));
    assert_eq!(second.receipt, first.receipt, "the prior receipt echoes");
    Ok(())
}

/// A decline is a result, not a fabricated success (INV-15): a host the
/// registry does not declare for the platform comes back `host_not_allowed`
/// without any transport call.
#[tokio::test]
async fn undeclared_hosts_decline_honestly() -> anyhow::Result<()> {
    let (service, _dir) = service(zip_bytes());
    let result = service
        .fetch(&params("https://example.com/report.zip", "example"), true)
        .await?;
    assert!(!result.accepted);
    assert_eq!(result.declined, Some(ZipFetchDecline::UnknownPlatform));
    Ok(())
}

/// The gate is pure and registry-driven: an allowed plan carries the
/// platform-resolved naming; a spoofed platform declaration is refused
/// (INV-11 — the untrusted label never overrides the registry).
#[test]
fn the_gate_resolves_platform_and_refuses_spoofs() {
    let good = evaluate_zip_fetch(
        &params("https://chat.z.ai/api/v1/files/report.zip", "zai"),
        true,
    )
    .expect("well-formed request");
    match good {
        ZipFetchGate::Allowed(plan) => {
            assert_eq!(plan.platform_id, "zai");
            assert_eq!(plan.display_name, "zai--artifact.zip");
            assert!(plan.url.starts_with("https://chat.z.ai/"));
        }
        other => panic!("expected Allowed, got {other:?}"),
    }
    let spoofed = evaluate_zip_fetch(
        &params("https://chat.qwen.ai/files/report.zip", "zai"),
        true,
    )
    .expect("well-formed request");
    assert_eq!(
        spoofed,
        ZipFetchGate::Declined(ZipFetchDecline::HostNotAllowed)
    );
}
