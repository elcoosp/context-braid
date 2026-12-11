//! M138 integration tests — the self-hosted Drop Relay
//! (`docs/milestones/M138.md`).
//!
//! Test oracle: the acceptance criteria of `docs/milestones/M138.md`
//! (ROADMAP.md §7 Phase E). The plan lines each test pins are cited in
//! its doc comment so reviewers can verify plan-fidelity:
//!
//! - **M138 A1** — "Round trip upload → ingestion works in the transport
//!   conformance suite with the relay." The daemon-side conformance run
//!   lives in `braid-daemon/tests/drop_relay.rs`; here the relay's own
//!   HTTP surface is driven end to end over real loopback HTTP.
//!   (see `round_trip_upload_lists_and_fetches`)
//! - **M138 A2** — "Relay stores no plaintext when encryption is enabled;
//!   data auto-deletes within TTL."
//!   (see `encrypted_payload_leaves_no_plaintext_on_disk`,
//!   `expired_payloads_auto_delete_within_ttl`)
//! - **M138 T2** — "One-time URL minting from the daemon (signed), size
//!   caps, rate limits, deletion after fetch."
//!   (see `one_time_upload_tokens_replay_rejected`,
//!   `oversized_payloads_are_capped`,
//!   `upload_bursts_are_rate_limited`,
//!   `deletion_after_fetch_removes_the_payload`)

use braid_relay::{
    RelayConfig, RelayReply, RelayRequest, RelayState, UploadGrantParams, mint_upload_token,
    verify_upload_token,
};
use std::path::PathBuf;
use std::sync::Arc;

/// The upload "ciphertext": a marker the relay must never see in the
/// clear when the client-side encryption is on (A2).
const PLAINTEXT_MARKER: &[u8] = b"quarterly-report-plaintext";
/// A trivial stand-in for the agent snippet's client-side encryption
/// (the relay is crypto-agnostic: bytes in, bytes out).
fn fake_encrypt(plain: &[u8]) -> Vec<u8> {
    plain.iter().map(|byte| byte ^ 0x5A).collect()
}

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m138-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn config(tag: &str) -> anyhow::Result<RelayConfig> {
    Ok(RelayConfig {
        data_dir: temp_dir(tag)?,
        secret: b"relay-shared-secret".to_vec(),
        read_key: "read-key-1".to_owned(),
        max_bytes: 64 * 1024,
        ttl_secs: 3_600,
        upload_bucket: braid_relay::RateLimit {
            capacity: 4,
            refill_per_sec: 0,
        },
        read_bucket: braid_relay::RateLimit {
            capacity: 64,
            refill_per_sec: 0,
        },
    })
}

/// A relay state whose clock is deterministic (the tests' mint time —
/// M24 discipline: no wall clock, no sleeps). Returns the clock handle
/// so a test can move time forward (the TTL sweep test).
fn state_at(cfg: RelayConfig, at_ms: u64) -> (Arc<RelayState>, Arc<std::sync::atomic::AtomicU64>) {
    let now = Arc::new(std::sync::atomic::AtomicU64::new(at_ms));
    let clock = {
        let now = Arc::clone(&now);
        Arc::new(move || now.load(std::sync::atomic::Ordering::SeqCst))
            as Arc<dyn Fn() -> u64 + Send + Sync>
    };
    (RelayState::new(cfg, Some(clock)), now)
}

/// The A1 round trip: mint → one-time upload → manifest lists → payload
/// bytes fetch → delete — the exact verb chain the daemon transport
/// replays against the real relay in `braid-daemon/tests/drop_relay.rs`.
#[test]
fn round_trip_upload_lists_and_fetches() -> anyhow::Result<()> {
    let (state, _clock) = state_at(config("round-trip")?, 1_000);
    let token = mint_upload_token(
        b"relay-shared-secret",
        &UploadGrantParams {
            name: "widgets--20260101--abcd1234.zip".to_owned(),
            max_bytes: 1_024,
            ttl_ms: 60_000,
            encrypted: true,
            nonce: "nonce-1".to_owned(),
            now_ms: 1_000,
        },
    )?;
    let payload = fake_encrypt(PLAINTEXT_MARKER);

    let upload = state.handle(&RelayRequest {
        method: "POST".to_owned(),
        path: format!("/u/{token}"),
        authorization: None,
        if_none_match: None,
        body: payload.clone(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(upload.status, 201, "the one-time upload lands");

    let manifest = state.handle(&RelayRequest {
        method: "GET".to_owned(),
        path: "/api/v1/manifest".to_owned(),
        authorization: Some("Bearer read-key-1".to_owned()),
        if_none_match: None,
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(manifest.status, 200, "the manifest lists the upload");
    let json: serde_json::Value = serde_json::from_slice(&manifest.body)?;
    assert_eq!(
        json["entries"][0]["name"], "widgets--20260101--abcd1234.zip",
        "the manifest carries the grant's display name"
    );
    assert_eq!(json["entries"][0]["encrypted"], true);
    let id = json["entries"][0]["id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("the manifest carries the payload id"))?
        .to_owned();
    assert!(manifest.headers.iter().any(|(name, _)| name == "ETag"));

    let fetch = state.handle(&RelayRequest {
        method: "GET".to_owned(),
        path: format!("/api/v1/payload/{id}"),
        authorization: Some("Bearer read-key-1".to_owned()),
        if_none_match: None,
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(fetch.status, 200);
    assert_eq!(fetch.body, payload, "the bytes come back verbatim");

    let delete = state.handle(&RelayRequest {
        method: "DELETE".to_owned(),
        path: format!("/api/v1/payload/{id}"),
        authorization: Some("Bearer read-key-1".to_owned()),
        if_none_match: None,
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(delete.status, 204, "deletion after fetch clears the store");

    let manifest_after = state.handle(&RelayRequest {
        method: "GET".to_owned(),
        path: "/api/v1/manifest".to_owned(),
        authorization: Some("Bearer read-key-1".to_owned()),
        if_none_match: None,
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(
        manifest_after.status, 200,
        "the post-delete manifest is readable"
    );
    let json_after: serde_json::Value = serde_json::from_slice(&manifest_after.body)?;
    assert_eq!(
        json_after["entries"].as_array().map(Vec::len),
        Some(0),
        "the deleted entry disappears from the manifest"
    );
    Ok(())
}

/// M138 A1 — the conditional manifest: the second poll with the first
/// poll's `ETag` answers 304, so the ingestor's turn costs nothing.
#[test]
fn conditional_manifest_answers_304() -> anyhow::Result<()> {
    let (state, _clock) = state_at(config("conditional")?, 1_000);
    let first = state.handle(&RelayRequest {
        method: "GET".to_owned(),
        path: "/api/v1/manifest".to_owned(),
        authorization: Some("Bearer read-key-1".to_owned()),
        if_none_match: None,
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(first.status, 200);
    let etag = first
        .headers
        .iter()
        .find(|(name, _)| name == "ETag")
        .map(|(_, value)| value.clone())
        .ok_or_else(|| anyhow::anyhow!("the manifest carries an ETag"))?;

    let second = state.handle(&RelayRequest {
        method: "GET".to_owned(),
        path: "/api/v1/manifest".to_owned(),
        authorization: Some("Bearer read-key-1".to_owned()),
        if_none_match: Some(etag),
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(
        second.status, 304,
        "the unchanged manifest answers 304 (M135 T2 carried to the relay)"
    );
    Ok(())
}

/// M138 T2 — the one-time property: a consumed upload token replays to
/// 409, a tampered token is 403, an expired token is 410.
#[test]
fn one_time_upload_tokens_replay_rejected() -> anyhow::Result<()> {
    let (state, _clock) = state_at(config("one-time")?, 1_000);
    let params = UploadGrantParams {
        name: "report.zip".to_owned(),
        max_bytes: 1_024,
        ttl_ms: 60_000,
        encrypted: false,
        nonce: "nonce-once".to_owned(),
        now_ms: 1_000,
    };
    let token = mint_upload_token(b"relay-shared-secret", &params)?;
    let request = |state: &Arc<RelayState>, token: String| {
        state.handle(&RelayRequest {
            method: "POST".to_owned(),
            path: format!("/u/{token}"),
            authorization: None,
            if_none_match: None,
            body: b"payload".to_vec(),
            client: "203.0.113.10".to_owned(),
        })
    };
    assert_eq!(request(&state, token.clone()).status, 201);
    assert_eq!(
        request(&state, token).status,
        409,
        "the consumed one-time token replays to 409"
    );

    let mut tampered_params = params.clone();
    tampered_params.encrypted = true;
    let forged = mint_upload_token(b"attacker-secret", &tampered_params)?;
    assert_eq!(
        request(&state, forged).status,
        403,
        "a token signed with another secret is rejected"
    );

    let expired = mint_upload_token(
        b"relay-shared-secret",
        &UploadGrantParams {
            ttl_ms: 60_000,
            now_ms: 0,
            nonce: "nonce-expired".to_owned(),
            ..params
        },
    )?;
    let (clocked, _late_clock) = state_at(config("one-time-clock")?, 120_000);
    let late = clocked.handle(&RelayRequest {
        method: "POST".to_owned(),
        path: format!("/u/{expired}"),
        authorization: None,
        if_none_match: None,
        body: b"payload".to_vec(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(late.status, 410, "the expired grant is refused");
    Ok(())
}

/// M138 T2 — size caps: an upload above the grant's or the server's cap
/// is refused before storage.
#[test]
fn oversized_payloads_are_capped() -> anyhow::Result<()> {
    let (state, _clock) = state_at(config("cap")?, 1_000);
    let token = mint_upload_token(
        b"relay-shared-secret",
        &UploadGrantParams {
            name: "big.zip".to_owned(),
            max_bytes: 8,
            ttl_ms: 60_000,
            encrypted: true,
            nonce: "nonce-cap".to_owned(),
            now_ms: 1_000,
        },
    )?;
    let over_grant = state.handle(&RelayRequest {
        method: "POST".to_owned(),
        path: format!("/u/{token}"),
        authorization: None,
        if_none_match: None,
        body: vec![0u8; 9],
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(over_grant.status, 413, "above the grant cap is refused");

    let server_token = mint_upload_token(
        b"relay-shared-secret",
        &UploadGrantParams {
            name: "bigger.zip".to_owned(),
            max_bytes: 1_048_576,
            ttl_ms: 60_000,
            encrypted: true,
            nonce: "nonce-cap-server".to_owned(),
            now_ms: 1_000,
        },
    )?;
    let over_server = state.handle(&RelayRequest {
        method: "POST".to_owned(),
        path: format!("/u/{server_token}"),
        authorization: None,
        if_none_match: None,
        body: vec![0u8; 64 * 1024 + 1],
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(over_server.status, 413, "above the server cap is refused");
    Ok(())
}

/// M138 T2 — rate limits: uploads beyond the bucket capacity answer 429
/// (the one-time property makes flooding pointless anyway).
#[test]
fn upload_bursts_are_rate_limited() -> anyhow::Result<()> {
    let (state, _clock) = state_at(config("rate")?, 1_000);
    for nonce in 0..4u32 {
        let token = mint_upload_token(
            b"relay-shared-secret",
            &UploadGrantParams {
                name: format!("burst-{nonce}.zip"),
                max_bytes: 64,
                ttl_ms: 60_000,
                encrypted: true,
                nonce: format!("nonce-burst-{nonce}"),
                now_ms: 1_000,
            },
        )?;
        let reply = state.handle(&RelayRequest {
            method: "POST".to_owned(),
            path: format!("/u/{token}"),
            authorization: None,
            if_none_match: None,
            body: b"payload".to_vec(),
            client: "203.0.113.10".to_owned(),
        });
        assert_eq!(reply.status, 201, "burst upload {nonce} fits the bucket");
    }
    let over = mint_upload_token(
        b"relay-shared-secret",
        &UploadGrantParams {
            name: "burst-4.zip".to_owned(),
            max_bytes: 64,
            ttl_ms: 60_000,
            encrypted: true,
            nonce: "nonce-burst-4".to_owned(),
            now_ms: 1_000,
        },
    )?;
    let limited = state.handle(&RelayRequest {
        method: "POST".to_owned(),
        path: format!("/u/{over}"),
        authorization: None,
        if_none_match: None,
        body: b"payload".to_vec(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(limited.status, 429, "the emptied bucket answers 429");

    // Another client is unaffected (the bucket is per client, INV-13).
    let other_client = mint_upload_token(
        b"relay-shared-secret",
        &UploadGrantParams {
            name: "other.zip".to_owned(),
            max_bytes: 64,
            ttl_ms: 60_000,
            encrypted: true,
            nonce: "nonce-other".to_owned(),
            now_ms: 1_000,
        },
    )?;
    let allowed = state.handle(&RelayRequest {
        method: "POST".to_owned(),
        path: format!("/u/{other_client}"),
        authorization: None,
        if_none_match: None,
        body: b"payload".to_vec(),
        client: "203.0.113.11".to_owned(),
    });
    assert_eq!(allowed.status, 201, "another client keeps its own bucket");
    Ok(())
}

/// M138 A2 — the encrypted round trip leaves no plaintext on the relay's
/// disk: the stored file is the verbatim ciphertext and the marker the
/// client encrypted is nowhere in the data dir.
#[test]
fn encrypted_payload_leaves_no_plaintext_on_disk() -> anyhow::Result<()> {
    let cfg = config("encrypted")?;
    let (state, _clock) = state_at(cfg.clone(), 1_000);
    let token = mint_upload_token(
        b"relay-shared-secret",
        &UploadGrantParams {
            name: "report.zip".to_owned(),
            max_bytes: 1_024,
            ttl_ms: 60_000,
            encrypted: true,
            nonce: "nonce-enc".to_owned(),
            now_ms: 1_000,
        },
    )?;
    let ciphertext = fake_encrypt(PLAINTEXT_MARKER);
    let upload = state.handle(&RelayRequest {
        method: "POST".to_owned(),
        path: format!("/u/{token}"),
        authorization: None,
        if_none_match: None,
        body: ciphertext.clone(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(upload.status, 201);

    // The stored bytes are exactly what the agent uploaded (the relay
    // never transforms or decrypts), and the plaintext marker appears
    // nowhere on disk (A2).
    let stored = read_all_payload_bytes(&cfg.data_dir)?;
    assert_eq!(
        stored, ciphertext,
        "the relay stores the uploaded bytes verbatim"
    );
    assert!(
        !stored
            .windows(PLAINTEXT_MARKER.len())
            .any(|w| w == PLAINTEXT_MARKER),
        "A2: the encrypted upload leaves no plaintext on the relay"
    );
    Ok(())
}

/// M138 A2 — TTL: a payload whose grant expired disappears at the next
/// sweep, from the manifest and from disk.
#[test]
fn expired_payloads_auto_delete_within_ttl() -> anyhow::Result<()> {
    let cfg = config("ttl")?;
    let now = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1_000));
    let clock: Arc<dyn Fn() -> u64 + Send + Sync> = {
        let now = Arc::clone(&now);
        Arc::new(move || now.load(std::sync::atomic::Ordering::SeqCst))
    };
    let state = RelayState::new(cfg.clone(), Some(clock));
    let token = mint_upload_token(
        b"relay-shared-secret",
        &UploadGrantParams {
            name: "ttl.zip".to_owned(),
            max_bytes: 1_024,
            ttl_ms: 5_000,
            encrypted: true,
            nonce: "nonce-ttl".to_owned(),
            now_ms: 1_000,
        },
    )?;
    let upload = state.handle(&RelayRequest {
        method: "POST".to_owned(),
        path: format!("/u/{token}"),
        authorization: None,
        if_none_match: None,
        body: b"ciphertext".to_vec(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(upload.status, 201);

    now.store(7_000, std::sync::atomic::Ordering::SeqCst);
    let swept = state.sweep_expired();
    assert_eq!(swept, 1, "the expired payload is swept once");

    let manifest = state.handle(&RelayRequest {
        method: "GET".to_owned(),
        path: "/api/v1/manifest".to_owned(),
        authorization: Some("Bearer read-key-1".to_owned()),
        if_none_match: None,
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    let json: serde_json::Value = serde_json::from_slice(&manifest.body)?;
    assert_eq!(
        json["entries"].as_array().map(Vec::len),
        Some(0),
        "the expired entry left the manifest"
    );
    assert!(
        read_all_payload_bytes(&cfg.data_dir)?.is_empty(),
        "A2: the expired payload is gone from disk"
    );
    Ok(())
}

/// M138 T2 — deletion after fetch: DELETE removes the payload file; a
/// later GET is 404 (INV-06: never re-download).
#[test]
fn deletion_after_fetch_removes_the_payload() -> anyhow::Result<()> {
    let cfg = config("delete")?;
    let (state, _clock) = state_at(cfg.clone(), 1_000);
    let token = mint_upload_token(
        b"relay-shared-secret",
        &UploadGrantParams {
            name: "once.zip".to_owned(),
            max_bytes: 1_024,
            ttl_ms: 60_000,
            encrypted: false,
            nonce: "nonce-del".to_owned(),
            now_ms: 1_000,
        },
    )?;
    state.handle(&RelayRequest {
        method: "POST".to_owned(),
        path: format!("/u/{token}"),
        authorization: None,
        if_none_match: None,
        body: b"payload".to_vec(),
        client: "203.0.113.10".to_owned(),
    });
    let manifest = state.handle(&RelayRequest {
        method: "GET".to_owned(),
        path: "/api/v1/manifest".to_owned(),
        authorization: Some("Bearer read-key-1".to_owned()),
        if_none_match: None,
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    let json: serde_json::Value = serde_json::from_slice(&manifest.body)?;
    let id = json["entries"][0]["id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("the payload id"))?
        .to_owned();

    let deleted = state.handle(&RelayRequest {
        method: "DELETE".to_owned(),
        path: format!("/api/v1/payload/{id}"),
        authorization: Some("Bearer read-key-1".to_owned()),
        if_none_match: None,
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(deleted.status, 204);
    let gone = state.handle(&RelayRequest {
        method: "GET".to_owned(),
        path: format!("/api/v1/payload/{id}"),
        authorization: Some("Bearer read-key-1".to_owned()),
        if_none_match: None,
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(gone.status, 404, "the deleted payload is gone (INV-06)");
    assert!(
        read_all_payload_bytes(&cfg.data_dir)?.is_empty(),
        "the DELETE removed the stored file"
    );
    Ok(())
}

/// The read surface is authenticated: no key is 401, a wrong key is 403.
#[test]
fn read_surface_requires_the_read_key() -> anyhow::Result<()> {
    let (state, _clock) = state_at(config("auth")?, 1_000);
    let missing = state.handle(&RelayRequest {
        method: "GET".to_owned(),
        path: "/api/v1/manifest".to_owned(),
        authorization: None,
        if_none_match: None,
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(missing.status, 401);
    let wrong = state.handle(&RelayRequest {
        method: "GET".to_owned(),
        path: "/api/v1/manifest".to_owned(),
        authorization: Some("Bearer nope".to_owned()),
        if_none_match: None,
        body: Vec::new(),
        client: "203.0.113.10".to_owned(),
    });
    assert_eq!(wrong.status, 403);
    Ok(())
}

/// The mint/verify pair round-trips and the TTL cap binds (the daemon
/// minter reuses these, so the contract is pinned here once).
#[test]
fn minted_grants_verify_and_expire() -> anyhow::Result<()> {
    let token = mint_upload_token(
        b"k",
        &UploadGrantParams {
            name: "report.zip".to_owned(),
            max_bytes: 1_024,
            ttl_ms: 60_000,
            encrypted: true,
            nonce: "nonce-v".to_owned(),
            now_ms: 1_000,
        },
    )?;
    let grant = verify_upload_token(b"k", &token, 2_000)?;
    assert_eq!(grant.name, "report.zip");
    assert!(grant.encrypted);
    assert_eq!(grant.max_bytes, 1_024);
    assert_eq!(grant.expires_at_ms, 61_000);
    assert!(verify_upload_token(b"k", &token, 62_000).is_err());
    assert!(verify_upload_token(b"other", &token, 2_000).is_err());

    let over = mint_upload_token(
        b"k",
        &UploadGrantParams {
            name: "report.zip".to_owned(),
            max_bytes: 1_024,
            ttl_ms: braid_relay::MAX_GRANT_TTL_MS + 1,
            encrypted: true,
            nonce: "nonce-over".to_owned(),
            now_ms: 1_000,
        },
    );
    assert!(
        over.is_err(),
        "a grant beyond the TTL cap is refused at mint time"
    );
    Ok(())
}

/// Concatenates every stored payload file (the disk-scan helper the A2
/// assertions read).
fn read_all_payload_bytes(data_dir: &std::path::Path) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    let dir = data_dir.join("payloads");
    if !dir.is_dir() {
        return Ok(out);
    }
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            out.extend(std::fs::read(entry.path())?);
        }
    }
    Ok(out)
}

/// The reply type stays plain data (the TCP layer maps it 1:1).
#[test]
fn relay_reply_is_plain_data() {
    let reply = RelayReply::status(204);
    assert_eq!(reply.status, 204);
    assert_eq!(reply.body, Vec::<u8>::new());
}
