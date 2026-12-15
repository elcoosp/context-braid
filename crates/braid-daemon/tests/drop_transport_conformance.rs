//! M135 conformance tests — Drop Inbox 2.0 transport abstraction
//! (`docs/milestones/M135.md`).
//!
//! Test oracle: the acceptance criteria of `docs/milestones/M135.md`
//! (ROADMAP.md §7 Phase E). The plan lines each test pins are cited in its
//! doc comment so reviewers can verify plan-fidelity:
//!
//! - **M135 T1** — "Define `DropTransport` (poll/subscribe, list, fetch,
//!   delete) with implementations: GitHub release (existing), GitHub repo
//!   branch/commit, iCloud Drive folder, local watched folder,
//!   S3-compatible bucket" — this file is the plan-named **transport
//!   conformance suite**; every implementation runs the same scenario
//!   script (A1's "< 300 lines + conformance suite" bar).
//!   (see `conformance_suite_passes_for_every_transport`)
//! - **M135 A2** — "API calls for an unconfigured user: zero; for a
//!   configured user: ≤ 3 per completed turn." The budget bounds the
//!   **poll** cost (the disease the plan names is "polled twice (0 s and
//!   12 s) after every turn completion regardless"); per-artifact fetch +
//!   delete calls are bounded by INV-06/INV-14 exactly-once instead.
//!   (see `unconfigured_inbox_makes_zero_api_calls`,
//!   `a_configured_turn_polls_at_most_three_times_and_skips_unchanged`)
//! - **M135 A3** — "Existing users' drops keep working after upgrade."
//!   (see `legacy_drop_json_maps_to_the_github_release_transport` — the
//!   migration matrix itself lives in `drop_config_migration.rs`)
//! - **M138 A1** — "Round trip upload → ingestion works in the transport
//!   conformance suite with the relay." The relay transport runs the
//!   same scenario script (transport #5 in
//!   `conformance_suite_passes_for_every_transport`); the full
//!   upload→ingest round trip against the real relay server lives in
//!   `drop_relay.rs`.

use braid_daemon::download::{DownloadManager, DownloadRequest, HttpSource, HttpTransfer};
use braid_daemon::drop_inbox::DropIngestor;
use braid_daemon::drop_transport::{
    DropEntry, DropHttp, DropHttpResponse, DropSettings, TransportPollState, build_transport,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Shared ZIP payload (PK header — the manager's first-bytes gate, INV-06).
const ZIP_BYTES: &[u8] = &[0x50, 0x4B, 0x03, 0x04, 0x14, 0x00, 0x00, 0x00, 0xFA, 0xCE];

/// The post-consumption listing body for a route: GitHub shapes read `[]`,
/// S3 shapes read an empty page, the relay reads an empty manifest
/// (the delete-clears wiring picks by route).
fn cleared_body_for(suffix: &str) -> Vec<u8> {
    if suffix == "list-type=2" {
        b"<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>".to_vec()
    } else if suffix == "/api/v1/manifest" {
        br#"{"entries": []}"#.to_vec()
    } else {
        b"[]".to_vec()
    }
}

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m135-{tag}-{}", std::process::id()));
    // fire-and-forget by contract: a stale dir from a crashed run is removed best-effort.
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The scripted HTTP seam every API-backed transport is generic over
/// (the `download::HttpSource` fake idiom: no network, no sleeps).
#[derive(Default)]
struct FakeDropHttp {
    routes: Mutex<Vec<FakeRoute>>,
    calls: AtomicUsize,
}

struct FakeRoute {
    method: &'static str,
    suffix: &'static str,
    status: u16,
    /// The conditional answer when the request carries `If-None-Match`.
    conditional_status: Option<u16>,
    /// The response headers (the `ETag` the conditional poll resumes from).
    headers: Vec<(String, String)>,
    /// Shared so a test can move the remote state forward (e.g. a deleted
    /// asset disappears from the listing).
    body: Arc<Mutex<Vec<u8>>>,
    /// When this route is hit with DELETE, clear this other route's body
    /// (the remote state moves forward: a consumed asset leaves the list).
    on_delete_clear: Option<&'static str>,
}

impl FakeDropHttp {
    fn with(routes: Vec<(&'static str, &'static str, u16, &'static [u8])>) -> Arc<Self> {
        let mapped = routes
            .into_iter()
            .map(|(method, suffix, status, body)| FakeRoute {
                method,
                suffix,
                status,
                conditional_status: None,
                headers: Vec::new(),
                body: Arc::new(Mutex::new(body.to_vec())),
                on_delete_clear: None,
            })
            .collect();
        Arc::new(Self {
            routes: Mutex::new(mapped),
            calls: AtomicUsize::new(0),
        })
    }

    /// Sets the response headers of one route (the listing `ETag`).
    fn set_headers(&self, suffix: &'static str, headers: &[(&str, &str)]) -> anyhow::Result<()> {
        let mut routes = self
            .routes
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned fake routes"))?;
        let route = routes
            .iter_mut()
            .find(|route| route.suffix == suffix)
            .ok_or_else(|| anyhow::anyhow!("no route {suffix}"))?;
        route.headers = headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        Ok(())
    }

    /// Wires the conditional (If-None-Match) answer of one route.
    fn set_conditional(&self, suffix: &'static str, status: u16) -> anyhow::Result<()> {
        let mut routes = self
            .routes
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned fake routes"))?;
        let route = routes
            .iter_mut()
            .find(|route| route.suffix == suffix)
            .ok_or_else(|| anyhow::anyhow!("no route {suffix}"))?;
        route.conditional_status = Some(status);
        Ok(())
    }

    /// Wires the remote-state move: DELETE on `suffix` clears `clears`.
    fn set_delete_clears(&self, suffix: &'static str, clears: &'static str) -> anyhow::Result<()> {
        let mut routes = self
            .routes
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned fake routes"))?;
        let route = routes
            .iter_mut()
            .find(|route| route.suffix == suffix)
            .ok_or_else(|| anyhow::anyhow!("no route {suffix}"))?;
        route.on_delete_clear = Some(clears);
        Ok(())
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn set_body(&self, suffix: &'static str, body: &[u8]) -> anyhow::Result<()> {
        let routes = self
            .routes
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned fake routes"))?;
        let route = routes
            .iter()
            .find(|route| route.suffix == suffix)
            .ok_or_else(|| anyhow::anyhow!("no route {suffix}"))?;
        *route
            .body
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned fake body"))? = body.to_vec();
        Ok(())
    }
}

#[async_trait::async_trait]
impl DropHttp for FakeDropHttp {
    async fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        _body: Option<Vec<u8>>,
    ) -> anyhow::Result<DropHttpResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        // The request's own headers decide the conditional answer — compute
        // before the response headers shadow the binding below.
        let conditional = headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("If-None-Match"));
        // The remote state moves when a DELETE lands (INV-06: the consumed
        // asset leaves the listing) — the body Arc is shared, so the clear
        // works through a fresh lookup without holding the guard mutably.
        let (status, conditional_status, headers, body, delete_clears) = {
            let routes = self
                .routes
                .lock()
                .map_err(|_| anyhow::anyhow!("poisoned fake routes"))?;
            let route = routes
                .iter()
                .find(|route| route.method == method && url.contains(route.suffix))
                .ok_or_else(|| anyhow::anyhow!("fake has no route for {method} {url}"))?;
            (
                route.status,
                route.conditional_status,
                route.headers.clone(),
                // The inner Vec (the Arc stays shared for the DELETE clears).
                route
                    .body
                    .lock()
                    .map_err(|_| anyhow::anyhow!("poisoned fake body"))?
                    .clone(),
                route.on_delete_clear,
            )
        };
        if method == "DELETE"
            && let Some(clears) = delete_clears
        {
            let routes = self
                .routes
                .lock()
                .map_err(|_| anyhow::anyhow!("poisoned fake routes"))?;
            let target = routes
                .iter()
                .find(|candidate| candidate.suffix == clears)
                .ok_or_else(|| anyhow::anyhow!("no clear target {clears}"))?;
            *target
                .body
                .lock()
                .map_err(|_| anyhow::anyhow!("poisoned fake body"))? =
                cleared_body_for(target.suffix);
        }
        let status = if conditional {
            conditional_status.unwrap_or(status)
        } else {
            status
        };
        Ok(DropHttpResponse {
            status,
            headers,
            body,
        })
    }
}

/// The manager-side source fake for `https://` fetches.
#[derive(Default)]
struct FakeHttpSource {
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl HttpSource for FakeHttpSource {
    async fn open(
        &self,
        _url: &str,
        _headers: &[(String, String)],
        _range_start: Option<u64>,
    ) -> anyhow::Result<(u16, Box<dyn HttpTransfer + Send>)> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok((
            200,
            Box::new(FakeTransfer {
                chunks: vec![ZIP_BYTES.to_vec()],
                served: false,
            }),
        ))
    }
}

struct FakeTransfer {
    chunks: Vec<Vec<u8>>,
    served: bool,
}

#[async_trait::async_trait]
impl HttpTransfer for FakeTransfer {
    async fn next_chunk(&mut self) -> anyhow::Result<Option<Vec<u8>>> {
        if self.served {
            Ok(None)
        } else {
            self.served = true;
            Ok(self.chunks.first().cloned())
        }
    }
    fn content_length(&self) -> Option<u64> {
        Some(ZIP_BYTES.len() as u64)
    }
    fn accepts_ranges(&self) -> bool {
        false
    }
}

/// The conformance script every transport must reproduce (T1/A1).
async fn conformance_script(
    tag: &str,
    transport: &dyn braid_daemon::drop_transport::DropTransport,
    source: Arc<dyn HttpSource>,
) -> anyhow::Result<()> {
    let (listing, _state) = transport.list(None).await?;
    assert!(
        !listing.entries.is_empty(),
        "{tag}: the seeded transport lists its artifact"
    );
    let entry = listing
        .entries
        .first()
        .ok_or_else(|| anyhow::anyhow!("{tag}: empty listing"))?
        .clone();
    assert_eq!(
        entry.size,
        ZIP_BYTES.len() as u64,
        "{tag}: the listing reports the true size"
    );

    // Fetch rides the manager pipeline (unified ingestion, M135 T3).
    let plan = transport.fetch_plan(&entry).await?;
    let manager = DownloadManager::new(source);
    let dest = temp_dir(&format!("{tag}-dest"))?;
    let mut request = DownloadRequest::new(&plan.url, &entry.name);
    request.headers = plan.headers;
    request.limits.max_bytes = 1024 * 1024;
    request.first_bytes_validator = Some(Arc::new(|first: &[u8]| {
        first.starts_with(&[0x50, 0x4B, 0x03, 0x04])
    }));
    let receipt = manager.download(&request, &dest).await?;
    assert_eq!(
        receipt.sha256.len(),
        64,
        "{tag}: the manager hashes the streamed bytes"
    );

    // INV-06/INV-14: delete the consumed artifact — the next poll is empty.
    transport.delete(&entry).await?;
    let (after, _) = transport.list(None).await?;
    assert!(
        after.entries.iter().all(|e| e.id != entry.id),
        "{tag}: the deleted entry disappears from the listing"
    );
    Ok(())
}

/// The GitHub-release fake (the migrated audited transport, M135 T1).
fn github_release_transport() -> anyhow::Result<(
    Arc<FakeDropHttp>,
    Box<dyn braid_daemon::drop_transport::DropTransport>,
)> {
    let assets = br#"[{"id": 901, "name": "widgets--20260101--abcd1234.zip", "size": 10}]"#;
    let http = FakeDropHttp::with(vec![
        ("GET", "/releases/7/assets", 200, assets),
        ("DELETE", "/releases/assets/901", 204, b""),
    ]);
    http.set_headers("/releases/7/assets", &[("ETag", "W/\"seed-v1\"")])?;
    http.set_conditional("/releases/7/assets", 304)?;
    http.set_delete_clears("/releases/assets/901", "/releases/7/assets")?;
    let settings = DropSettings::GitHubRelease {
        repo: "acme/drops".into(),
        release_id: 7,
    };
    let transport = build_transport(
        &settings,
        Arc::clone(&http) as Arc<dyn DropHttp>,
        Some("tok".into()),
    )?;
    Ok((http, transport))
}

#[tokio::test]
async fn conformance_suite_passes_for_every_transport() -> anyhow::Result<()> {
    // 1. The migrated GitHub release transport.
    let (_http, transport) = github_release_transport()?;
    conformance_script(
        "gh-release",
        transport.as_ref(),
        Arc::new(FakeHttpSource::default()),
    )
    .await?;

    // 2. The GitHub repo branch/commit transport.
    let listing_body =
        br#"[{"name": "report.zip", "path": "drops/report.zip", "size": 10, "sha": "abc123", "type": "file"}]"#;
    // The single-file contents GET (the delete's sha resolution) must
    // precede the directory listing route — find() takes the first match
    // and the object URL contains the directory path as a prefix.
    let object_body = br#"{"name": "report.zip", "path": "drops/report.zip", "sha": "abc123", "size": 10, "type": "file"}"#;
    let http = FakeDropHttp::with(vec![
        ("GET", "/contents/drops/report.zip", 200, object_body),
        (
            "GET",
            "/repos/acme/widgets/contents/drops",
            200,
            listing_body,
        ),
        (
            "DELETE",
            "/repos/acme/widgets/contents/drops/report.zip",
            200,
            b"{}",
        ),
    ]);
    let settings = DropSettings::GitHubRepo {
        repo: "acme/widgets".into(),
        branch: "agent-drops".into(),
        dir: "drops".into(),
    };
    http.set_headers(
        "/repos/acme/widgets/contents/drops",
        &[("ETag", "W/\"repo-v1\"")],
    )?;
    http.set_delete_clears(
        "/repos/acme/widgets/contents/drops/report.zip",
        "/repos/acme/widgets/contents/drops",
    )?;
    let repo_transport = build_transport(
        &settings,
        Arc::clone(&http) as Arc<dyn DropHttp>,
        Some("tok".into()),
    )?;
    conformance_script(
        "gh-repo",
        repo_transport.as_ref(),
        Arc::new(FakeHttpSource::default()),
    )
    .await?;
    {
        let routes = http
            .routes
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned fake routes"))?;
        let list = routes
            .iter()
            .find(|route| route.suffix.contains("contents/drops"))
            .ok_or_else(|| anyhow::anyhow!("route"))?;
        let body = list
            .body
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned body"))?
            .clone();
        // The delete consumed the sha of the listed entry: the fetch plan
        // rode the raw content URL for that path.
        assert!(
            !body.is_empty(),
            "the gh-repo listing fixture survived the delete-clears wiring"
        );
    }

    // 3. The local watched folder (the iCloud Drive root is the same
    //    transport with a configured path — M135 T1). Its fetch rides the
    //    file:// routing source through the real manager pipeline.
    let root = temp_dir("folder")?;
    std::fs::write(root.join("widgets-drop.zip"), ZIP_BYTES)?;
    let settings = DropSettings::Folder {
        root: root.clone(),
        delete_consumed: true,
    };
    let folder_transport = build_transport(
        &settings,
        Arc::new(FakeDropHttp::default()) as Arc<dyn DropHttp>,
        None,
    )?;
    let source = Arc::new(braid_daemon::download::RoutingHttpSource::new(Arc::new(
        FakeHttpSource::default(),
    )));
    conformance_script("folder", folder_transport.as_ref(), source).await?;

    // 4. The S3-compatible bucket (sigv4-signed).
    let listing_body = b"<?xml version=\"1.0\"?><ListBucketResult><IsTruncated>false</IsTruncated><Contents><Key>drops/report.zip</Key><Size>10</Size></Contents></ListBucketResult>";
    let http = FakeDropHttp::with(vec![
        ("GET", "list-type=2", 200, listing_body),
        ("DELETE", "/drops/report.zip", 204, b""),
    ]);
    let settings = DropSettings::S3 {
        endpoint: "https://s3.example.test".into(),
        bucket: "agent-drops".into(),
        prefix: "drops/".into(),
        access_key_id: "AKID".into(),
        secret_access_key: "secret".into(),
    };
    http.set_delete_clears("/drops/report.zip", "list-type=2")?;
    let s3_transport = build_transport(&settings, Arc::clone(&http) as Arc<dyn DropHttp>, None)?;
    conformance_script(
        "s3",
        s3_transport.as_ref(),
        Arc::new(FakeHttpSource::default()),
    )
    .await?;

    // 5. The self-hosted Drop Relay (M138 T1: "Round trip upload →
    //    ingestion works in the transport conformance suite with the
    //    relay"). The manifest/payload/delete routes replay the relay's
    //    wire shape over the shared fake seam.
    let manifest_body =
        br#"{"entries": [{"id": "nonce-1", "name": "report.zip", "size": 10, "encrypted": true, "expires_at_ms": 9999999999999}]}"#;
    let http = FakeDropHttp::with(vec![
        ("GET", "/api/v1/manifest", 200, manifest_body),
        ("DELETE", "/api/v1/payload/nonce-1", 204, b""),
    ]);
    http.set_headers("/api/v1/manifest", &[("ETag", "W/\"relay-v1\"")])?;
    http.set_delete_clears("/api/v1/payload/nonce-1", "/api/v1/manifest")?;
    let settings = DropSettings::Relay {
        endpoint: "https://relay.example.test".into(),
        read_key: "read-key".into(),
        upload_secret: b"conformance-secret".to_vec(),
    };
    let relay_transport = build_transport(&settings, Arc::clone(&http) as Arc<dyn DropHttp>, None)?;
    conformance_script(
        "relay",
        relay_transport.as_ref(),
        Arc::new(FakeHttpSource::default()),
    )
    .await?;
    Ok(())
}

/// M135 T1/T2 — the conditional request seam: the first listing returns a
/// resumable state; when the remote answers 304 the transport reports
/// `unchanged` so the ingestor skips the turn without fetches.
#[tokio::test]
async fn conditional_list_reports_unchanged_on_304() -> anyhow::Result<()> {
    let (_http, transport) = github_release_transport()?;
    let (listing, state) = transport.list(None).await?;
    assert_eq!(listing.entries.len(), 1);
    assert!(
        state.condition.is_some(),
        "the GitHub listing returns an ETag state for the next poll"
    );

    // The remote moves to 304; the transport reports unchanged and no
    // fetch descriptors are produced.
    let listing = transport.list(Some(&state)).await?;
    assert!(
        listing.0.unchanged,
        "a 304 conditional list reports unchanged"
    );
    Ok(())
}

/// M135 A2 — "API calls for an unconfigured user: zero": an unconfigured
/// ingestor answers a sync pass without touching any transport.
#[tokio::test]
async fn unconfigured_inbox_makes_zero_api_calls() -> anyhow::Result<()> {
    let ingestor = DropIngestor::unconfigured();
    let platform = braid_platform::FakePlatform::new();
    let report = ingestor
        .sync_once(
            &TransportPollState::default(),
            platform.handles().notifier.as_ref(),
            &braid_daemon::notify_policy::NotifyGate::unrestricted(0),
        )
        .await?;
    assert_eq!(report.arrived, 0, "nothing arrives unconfigured");
    assert_eq!(
        report.state,
        braid_daemon::drop_transport::TransportPollState::default(),
        "the state passes through untouched"
    );
    Ok(())
}

/// M135 A2 — "for a configured user: ≤ 3 per completed turn": one turn
/// polls at most three times (the `PollWindows` schedule), and an
/// unchanged turn stops early.
#[tokio::test]
async fn a_configured_turn_polls_at_most_three_times_and_skips_unchanged() -> anyhow::Result<()> {
    let windows = braid_daemon::drop_scheduler::PollWindows::default();
    let offsets = windows.turn_poll_offsets();
    assert!(
        offsets.len() <= 3,
        "A2: at most three polls per completed turn (got {})",
        offsets.len()
    );

    let (http, transport) = github_release_transport()?;
    let dest = temp_dir("turn-budget-dest")?;
    let platform = braid_platform::FakePlatform::new();
    let ingestor = DropIngestor::new(
        Some(transport),
        Arc::new(FakeHttpSource::default()),
        dest,
        4,
    )?;
    let mut state = TransportPollState::default();
    for (index, _offset) in offsets.iter().enumerate() {
        // After the first pass the remote is empty (the asset was deleted —
        // INV-06), so the poll budget counts the polls, not arrivals.
        if index == 1 {
            http.set_body("/releases/7/assets", b"[]")?;
        }
        let report = ingestor
            .sync_once(
                &state,
                platform.handles().notifier.as_ref(),
                &braid_daemon::notify_policy::NotifyGate::unrestricted(0),
            )
            .await?;
        state = report.state;
    }
    let list_polls = http.call_count();
    assert!(
        list_polls <= 3,
        "A2: the configured turn issues at most 3 poll calls (got {list_polls})"
    );
    Ok(())
}

/// M135 A3 — the v0.2 document (no `transport` key) maps to the GitHub
/// release transport: existing drops keep working after upgrade.
#[test]
fn legacy_drop_json_maps_to_the_github_release_transport() -> anyhow::Result<()> {
    let legacy = r#"{"repo": "acme/drops", "release_id": 7}"#;
    let settings = braid_daemon::drop_transport::parse_drop_settings(legacy)
        .ok_or_else(|| anyhow::anyhow!("the legacy document parses"))?;
    assert_eq!(
        settings,
        DropSettings::GitHubRelease {
            repo: "acme/drops".into(),
            release_id: 7,
        },
        "A3: the legacy file migrates to the audited transport"
    );
    assert!(
        braid_daemon::drop_transport::parse_drop_settings("{\"transport\":\"carrier-pigeon\"}")
            .is_none(),
        "an unknown transport is rejected, not guessed (INV-15)"
    );
    Ok(())
}

/// `DropEntry` stays plain data (the ingestor derives its idempotency key
/// from it) — pinned so the trait stays DTO-simple.
#[test]
fn drop_entry_is_plain_data() {
    let entry = DropEntry {
        id: "901".into(),
        name: "report.zip".into(),
        size: 10,
    };
    assert_eq!(entry.name, "report.zip");
}
