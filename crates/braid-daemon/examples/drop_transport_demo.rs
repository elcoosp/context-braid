//! M135 demo (`docs/milestones/M135.md` T1/T2): drives the Drop Inbox
//! ingestor over the watched-folder transport on the `FakePlatform` —
//! the transport seam the plan added around the audited GitHub-release
//! flow. Shows the A2 contract end to end: an unconfigured inbox makes
//! zero calls, a configured turn polls the exponential windows
//! (conditional answers stop early), one landing per artifact (INV-06/14).
//!
//! ```sh
//! cargo run -p braid-daemon --example drop_transport_demo
//! ```

use braid_daemon::download::LocalFileSource;
use braid_daemon::drop_inbox::DropIngestor;
use braid_daemon::drop_scheduler::PollWindows;
use braid_daemon::drop_transport::{DropSettings, TransportPollState, build_transport};
use std::sync::Arc;
use std::time::Duration;

fn main() {
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("demo runtime: {err}"))
        .and_then(|runtime| {
            runtime.block_on(async {
                let dir = std::env::temp_dir().join(format!(
                    "braid-m135-demo-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0_u128, |duration| duration.as_nanos())
                ));
                tokio::fs::create_dir_all(&dir)
                    .await
                    .map_err(|err| format!("demo dir: {err}"))?;
                println!("M135 Drop Inbox transports — folder transport, no network (INV-08)\n");

                // A2: the unconfigured ingestor answers with zero work —
                // structurally nothing to call with.
                let platform = braid_platform::FakePlatform::new();
                let notifier = platform.handles().notifier;
                let unconfigured = DropIngestor::unconfigured();
                let report = unconfigured
                    .sync_once(
                        &TransportPollState::default(),
                        notifier.as_ref(),
                        &braid_daemon::notify_policy::NotifyGate::unrestricted(0),
                    )
                    .await
                    .map_err(|err| format!("unconfigured pass: {err}"))?;
                println!(
                    "unconfigured pass: arrived {} (A2: zero API calls — no transport wired)\n",
                    report.arrived
                );

                // The watched-folder transport (an iCloud Drive drop folder
                // is the same transport with the Drive path as the root).
                let root = dir.join("drops");
                tokio::fs::create_dir_all(&root)
                    .await
                    .map_err(|err| format!("demo drops dir: {err}"))?;
                let zip = root.join("widgets--20260101--deadbeef.zip");
                tokio::fs::write(&zip, b"PK\x03\x04demo-zip-payload-m135")
                    .await
                    .map_err(|err| format!("demo fixture: {err}"))?;
                let settings = DropSettings::Folder {
                    root: root.clone(),
                    delete_consumed: true,
                };
                println!("configured transport: {}", settings.kind());
                println!(
                    "turn windows (T2): {:?}\n",
                    PollWindows::default()
                        .turn_poll_offsets()
                        .iter()
                        .map(Duration::as_secs)
                        .collect::<Vec<_>>()
                );

                let transport = build_transport(&settings, Arc::new(NoHttp), None)
                    .map_err(|err| format!("transport build: {err}"))?;
                let downloads = dir.join("downloads");
                // The fetch rides the local file source through the
                // manager pipeline (the same .part/inspection/rename path
                // the HTTP transports use).
                let ingestor =
                    DropIngestor::new(Some(transport), Arc::new(LocalFileSource), downloads, 512)
                        .map_err(|err| format!("ingestor build: {err}"))?;

                // Pass 1 (the immediate window): lists, lands, consumes.
                let mut state = TransportPollState::default();
                let report = ingestor
                    .sync_once(
                        &state,
                        notifier.as_ref(),
                        &braid_daemon::notify_policy::NotifyGate::unrestricted(0),
                    )
                    .await
                    .map_err(|err| format!("pass 1: {err}"))?;
                println!("pass 1: arrived {} archive(s)", report.arrived);
                state = report.state;
                println!(
                    "  fingerprint state carried: {:?}\n",
                    state.condition.is_some()
                );

                // Pass 2 (the 12 s window, played immediately): the folder
                // fingerprint matches — the conditional answer stops the
                // turn with zero fetches (T2).
                let report = ingestor
                    .sync_once(
                        &state,
                        notifier.as_ref(),
                        &braid_daemon::notify_policy::NotifyGate::unrestricted(0),
                    )
                    .await
                    .map_err(|err| format!("pass 2: {err}"))?;
                println!(
                    "pass 2: arrived {} (the T2 conditional early stop)",
                    report.arrived
                );

                // INV-06: the consumed artifact left the watched folder.
                let remaining = tokio::fs::read_dir(&root)
                    .await
                    .map_err(|err| format!("demo scan: {err}"))?
                    .next_entry()
                    .await
                    .map_err(|err| format!("demo scan: {err}"))?
                    .is_some();
                println!("watched folder empty after consumption: {remaining}");

                // fire-and-forget by contract: demo hygiene is best-effort.
                let _ = tokio::fs::remove_dir_all(&dir).await;
                Ok(())
            })
        });
    if let Err(message) = result {
        eprintln!("demo failed: {message}");
        std::process::exit(1);
    }
}

/// The folder transport never touches the API seam; a call here is a bug
/// (INV-08: network only to user-configured destinations).
struct NoHttp;

#[async_trait::async_trait]
impl braid_daemon::drop_transport::DropHttp for NoHttp {
    async fn request(
        &self,
        _method: &str,
        _url: &str,
        _headers: &[(String, String)],
        _body: Option<Vec<u8>>,
    ) -> anyhow::Result<braid_daemon::drop_transport::DropHttpResponse> {
        Err(anyhow::anyhow!(
            "the folder transport performs no HTTP calls (INV-08)"
        ))
    }
}
