//! Demonstrates the self-hosted relay transport (M138,
//! `docs/milestones/M138.md`) over a scripted `DropHttp` fake (no network —
//! the M24 discipline): the daemon mints a signed one-time upload URL, polls
//! the relay listing, builds the fetch plan, and consumes the entry. Run with
//! `cargo run -p braid-daemon --example drop_relay_transport_demo`.

use braid_daemon::drop_transport::{
    DropHttp, DropHttpResponse, DropSettings, build_transport, mint_relay_upload_url,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const SECRET: &[u8] = b"demo-secret";
const READ_KEY: &str = "demo-read-key";
const LISTING: &[u8] = br#"[{"id":"relay-1","name":"widgets.zip","size":10}]"#;

/// A scripted `DropHttp` serving one relay listing that clears on DELETE (the
/// M135 fake idiom, pared to the relay's two routes).
#[derive(Default)]
struct FakeHttp {
    list_body: Mutex<Vec<u8>>,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl DropHttp for FakeHttp {
    async fn request(
        &self,
        method: &str,
        url: &str,
        _headers: &[(String, String)],
        _body: Option<Vec<u8>>,
    ) -> anyhow::Result<DropHttpResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if method == "GET" && url.contains(READ_KEY) {
            let body = self
                .list_body
                .lock()
                .map_err(|err| anyhow::anyhow!("poisoned demo body: {err}"))?
                .clone();
            Ok(DropHttpResponse {
                status: 200,
                headers: vec![("ETag".into(), "\"demo-v1\"".into())],
                body,
            })
        } else if method == "DELETE" {
            *self
                .list_body
                .lock()
                .map_err(|err| anyhow::anyhow!("poisoned demo body: {err}"))? = b"[]".to_vec();
            Ok(DropHttpResponse {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            })
        } else {
            Err(anyhow::anyhow!("no demo route for {method} {url}"))
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let http = Arc::new(FakeHttp {
        list_body: Mutex::new(LISTING.to_vec()),
        calls: AtomicUsize::new(0),
    });
    let settings = DropSettings::Relay {
        endpoint: "https://relay.example.test".into(),
        read_key: READ_KEY.into(),
        upload_secret: SECRET.to_vec(),
    };
    let transport = build_transport(&settings, Arc::clone(&http) as Arc<dyn DropHttp>, None)?;

    // M138 T2 — the daemon mints the signed one-time upload URL for the agent.
    let upload_url = mint_relay_upload_url(
        "https://relay.example.test",
        SECRET,
        1_700_000_000_000,
        60_000,
        READ_KEY,
    )?;
    println!("daemon minted upload URL: {upload_url}");

    // The daemon polls the relay listing by read key.
    let (listing, state) = transport.list(None).await?;
    println!(
        "GET /u/{READ_KEY} -> {} upload(s) (ETag: {:?})",
        listing.entries.len(),
        state.condition
    );
    for entry in &listing.entries {
        println!("  - {} ({} bytes)", entry.name, entry.size);
    }

    let entry = listing
        .entries
        .first()
        .ok_or_else(|| anyhow::anyhow!("the demo relay listing is empty"))?;
    let plan = transport.fetch_plan(entry).await?;
    println!("fetch plan -> {plan_url}", plan_url = plan.url);

    // INV-06 — consume the entry; the next poll is empty.
    transport.delete(entry).await?;
    let (after, _) = transport.list(None).await?;
    println!("after consume -> {} upload(s)", after.entries.len());
    println!(
        "demo done ({} API calls)",
        http.calls.load(Ordering::SeqCst)
    );
    Ok(())
}
