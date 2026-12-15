//! M48 demo (`docs/milestones/M48.md` T3): drives the daemon-assisted
//! artifact fetch end to end — one consented fetch that lands through the
//! M133 `DownloadManager` pipeline (streaming, the M134 inspection gate,
//! quarantine, atomic rename), one decline (the consent gate off) and one
//! exactly-once redelivery (INV-14), with the receipts printed.
//!
//! The transport is scripted (M24 discipline — deterministic, no network):
//! production wires [`braid_daemon::download::RoutingHttpSource`] over the
//! shared reqwest client, and the gate still demands https + a registry
//! host before anything leaves the machine (INV-08).
//!
//! ```sh
//! cargo run -p braid-daemon --example zip_fetch_demo
//! ```

use braid_daemon::download::{HttpSource, HttpTransfer};
use braid_daemon::zip_fetch::{ZipFetchLedger, ZipFetchService};
use braid_proto::v2::ZipFetchParams;
use std::sync::{Arc, Mutex};

fn params(url: &str) -> ZipFetchParams {
    ZipFetchParams {
        url: url.to_string(),
        platform_id: "zai".into(),
        conversation_id: "c7f3b2a9d8e4".into(),
        artifact_id: url.to_string(),
        profile_id: braid_proto::DEFAULT_PROFILE_ID.into(),
    }
}

/// The scripted source: serves `payload` for any https request — the same
/// seam the tests and the bench drive (M24: deterministic, no sleeps).
struct ScriptedSource {
    payload: Vec<u8>,
}

#[async_trait::async_trait]
impl HttpSource for ScriptedSource {
    async fn open(
        &self,
        _url: &str,
        _headers: &[(String, String)],
        _range_start: Option<u64>,
    ) -> anyhow::Result<(u16, Box<dyn HttpTransfer + Send>)> {
        let transfer = ScriptedTransfer {
            chunks: self.payload.chunks(32 * 1024).map(<[u8]>::to_vec).collect(),
            content_length: Some(self.payload.len() as u64),
        };
        Ok((200, Box::new(transfer)))
    }
}

struct ScriptedTransfer {
    chunks: Vec<Vec<u8>>,
    content_length: Option<u64>,
}

#[async_trait::async_trait]
impl HttpTransfer for ScriptedTransfer {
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
        true
    }
}

/// A real archive fixture (the M134 inspection gate demands a valid
/// central directory).
fn fixture_zip() -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(&mut buffer);
    writer
        .start_file("report.txt", zip::write::SimpleFileOptions::default())
        .expect("fixture entry");
    std::io::Write::write_all(&mut writer, b"daemon-assisted artifact payload")
        .expect("fixture payload");
    writer.finish().expect("fixture archive");
    buffer.into_inner()
}

fn main() {
    let result = run().map_err(|err| format!("{err:#}"));
    if let Err(message) = result {
        eprintln!("demo failed: {message}");
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(demo())
}

async fn demo() -> anyhow::Result<()> {
    let downloads = std::env::temp_dir().join(format!("braid-m48-demo-{}", std::process::id()));
    let ledger = Arc::new(Mutex::new(ZipFetchLedger::default()));
    let service = ZipFetchService::new(
        Arc::new(ScriptedSource {
            payload: fixture_zip(),
        }),
        downloads,
        ledger,
    )?;

    // The registry-hosted https URL: the gate's allow-list resolves it
    // through the generated PLATFORMS table (H-044 suffix semantics).
    let url = "https://chat.z.ai/api/v1/files/report.zip";
    println!("M48 daemon-assisted fetch (docs/milestones/M48.md T3)");
    println!("artifact: {url}");

    // 1. The consent gate off (the daemon default, INV-08): honest decline.
    let declined = service.fetch(&params(url), false).await?;
    println!(
        "consent off  -> accepted={} declined={:?}",
        declined.accepted,
        declined.declined.expect("the gate declines")
    );

    // 2. Consented: the archive lands through the full pipeline.
    let landed = service.fetch(&params(url), true).await?;
    let receipt = landed
        .receipt
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("accepted fetch without a receipt"))?;
    println!(
        "consented    -> accepted=true bytes={} sha256={}… path={}",
        receipt.bytes,
        &receipt.sha256[..12],
        receipt.path
    );

    // 3. The redelivery (INV-14 exactly-once): `AlreadyFetched`, receipt echo.
    let again = service.fetch(&params(url), true).await?;
    println!(
        "redelivery   -> accepted={} declined={:?}",
        again.accepted,
        again.declined.expect("the ledger declines the re-fetch")
    );

    let _ = std::fs::remove_dir_all(service.downloads_dir());
    println!("demo done — the pipeline, the consent gate and the ledger all behaved.");
    Ok(())
}
