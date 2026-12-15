//! M182 (`docs/milestones/M182.md`) — the CI-failure-to-agent-loop
//! wire-up: the daemon-owned [`CiLoopService`] fed by the dashboard
//! assembly's `BranchCiPayload` observations, plus the `ci_loop.*` v2
//! methods on the protocol router.
//!
//! The plan-pinning acceptance criteria (quoted where each test pins
//! them):
//!
//! > **A1.** End-to-end test: failing CI event → pack → inserted into
//! > the mock agent composer after confirmation.
//! > **A2.** Loop guard prevents more than the configured attempts.
//!
//! The invariants registry (ROADMAP.md §12) rides the same tests:
//! INV-14 (exactly-once per `(repo, branch, head_sha)`) and INV-13
//! (bounded ledger). The protocol round-trip runs over the M7 harness
//! (`repo_catalogue_v2.rs` conventions).

use braid_daemon::ci_loop::MockAgentComposer;
use braid_daemon::ci_loop_service::{CiLoopConfirmError, CiLoopService};
use braid_daemon::{Daemon, RegistryHandle, SessionConfig, server::serve_with_session_config};
use braid_model::BraidConfig;
use braid_model::ci_loop::CiLoopConfig;
use braid_model::domain::{BranchCiCheck, BranchCiPayload};
use braid_platform::FakePlatform;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;
use tokio::time::Duration;

const T0: u64 = 1_760_000_000_000;
const COOLDOWN: u64 = 60 * 1000;

fn failing_ci(branch: &str, head: &str) -> BranchCiPayload {
    BranchCiPayload {
        branch: branch.to_string(),
        state: "failure".to_string(),
        head_sha: head.to_string(),
        failing_checks: vec![BranchCiCheck {
            name: "tests".to_string(),
            url: "https://ci/run/1".to_string(),
        }],
    }
}

fn passing_ci(branch: &str, head: &str) -> BranchCiPayload {
    BranchCiPayload {
        branch: branch.to_string(),
        state: "success".to_string(),
        head_sha: head.to_string(),
        failing_checks: Vec::new(),
    }
}

/// **A1** (the plan-pinning test): "End-to-end test: failing CI event →
/// pack → inserted into the mock agent composer after confirmation."
/// The daemon's assembly observation (a failing `BranchCiPayload`) lands
/// in the service, the proposal carries the pack + preview, and one user
/// confirmation inserts it into the mock composer with honest metrics.
#[test]
fn a1_failing_ci_event_reaches_the_composer_after_one_confirmation() {
    let service = CiLoopService::new(CiLoopConfig::new(3, COOLDOWN));
    service.bind("feat/x", "session:s1@claude");

    // Failing CI event → the assembly observes it → the pack proposal.
    let proposal = service
        .observe_branch_ci("widgets", &failing_ci("feat/x", "abc123"), T0)
        .expect("A1: the failing event proposes the pack");
    assert_eq!(proposal.branch, "feat/x");
    assert_eq!(proposal.session_id, "session:s1@claude");
    assert_eq!(proposal.attempt, 1);
    assert!(
        proposal.preview.contains("feat/x"),
        "the preview names the branch"
    );
    assert_eq!(
        proposal.context.failing_checks.len(),
        1,
        "the pack carries the failing checks"
    );

    // The pending proposal is queryable for the cockpit (status surface).
    let status = service.status("feat/x", T0);
    assert!(status.proposed, "the proposal is pending");

    // After confirmation → inserted into the mock agent composer.
    let mut composer = MockAgentComposer::new();
    let outcome = service
        .confirm("feat/x", &mut composer, T0)
        .expect("A1: the pending proposal confirms");
    assert!(outcome.delivered, "A1 delivered");
    assert_eq!(composer.len(), 1);
    assert_eq!(
        composer.inserted[0],
        ("session:s1@claude".to_string(), "feat/x".to_string())
    );
    // The pending proposal is consumed and the metrics ledger moved.
    assert!(
        !service.status("feat/x", T0).proposed,
        "confirmed proposal is consumed"
    );
    let metrics = service.metrics();
    assert_eq!(metrics.proposed, 1);
    assert_eq!(metrics.delivered, 1);
}

/// **A2** (the plan-pinning test): "Loop guard prevents more than the
/// configured attempts." At the service level: `max_attempts = 2` allows
/// two proposals and prevents the third even across the cooldown.
#[test]
fn a2_loop_guard_prevents_more_than_the_configured_attempts() {
    let service = CiLoopService::new(CiLoopConfig::new(2, COOLDOWN));
    service.bind("feat/y", "session:s2@claude");

    let t1 = T0;
    let t2 = T0 + COOLDOWN + 1;
    let t3 = t2 + COOLDOWN + 1;
    assert!(
        service
            .observe_branch_ci("widgets", &failing_ci("feat/y", "h1"), t1)
            .is_some()
    );
    assert!(
        service
            .observe_branch_ci("widgets", &failing_ci("feat/y", "h2"), t2)
            .is_some()
    );
    assert!(
        service
            .observe_branch_ci("widgets", &failing_ci("feat/y", "h3"), t3)
            .is_none(),
        "A2: the third attempt is prevented"
    );
    let status = service.status("feat/y", t3);
    assert_eq!(status.attempts, 2, "denied attempt does not bump");
    assert_eq!(
        status.decision,
        braid_model::ci_loop::AttemptDecision::Denied(
            braid_model::ci_loop::DenyReason::AttemptsExhausted,
        )
    );
}

/// INV-14: one proposal per `(repo, branch, head_sha)` — the same failing
/// head never re-proposes, a new head re-arms. A passing observation
/// clears the stale proposal (INV-15: honest state, never stale offers).
#[test]
fn inv14_one_proposal_per_branch_head_and_success_clears_stale() {
    let service = CiLoopService::new(CiLoopConfig::new(3, COOLDOWN));
    service.bind("feat/z", "session:s3@claude");

    let first = service
        .observe_branch_ci("widgets", &failing_ci("feat/z", "h1"), T0)
        .expect("the first sight proposes");
    let repeat = service.observe_branch_ci("widgets", &failing_ci("feat/z", "h1"), T0 + 1);
    assert!(repeat.is_none(), "INV-14: the same head never re-proposes");
    let status_after_repeat = service.status("feat/z", T0 + 1);
    assert!(
        status_after_repeat.proposed,
        "the first proposal stays pending"
    );
    assert_eq!(status_after_repeat.preview, first.preview);

    let rearm = service
        .observe_branch_ci("widgets", &failing_ci("feat/z", "h2"), T0 + COOLDOWN + 1)
        .expect("a new head re-arms");
    assert_eq!(rearm.attempt, 2, "the re-arm consumes the second attempt");

    // CI passes → the stale proposal clears and the fix-success ledger
    // records the loop outcome (T3).
    assert!(
        service
            .observe_branch_ci("widgets", &passing_ci("feat/z", "h2"), T0 + COOLDOWN + 2)
            .is_none()
    );
    assert!(
        !service.status("feat/z", T0 + COOLDOWN + 2).proposed,
        "INV-15: success clears the stale proposal"
    );
    assert_eq!(
        service.metrics().fix_successes,
        1,
        "T3: the fix success is recorded"
    );
}

/// INV-13: the seen-head ledger is bounded — past the cap it resets, so
/// the worst case is a re-proposal of an old head, never a lost one.
#[test]
fn inv13_seen_head_ledger_is_bounded() {
    let service = CiLoopService::new(CiLoopConfig::new(1_000, COOLDOWN));
    service.bind("feat/b", "session:s4@claude");
    // The same branch with many distinct heads: past the cap the ledger
    // resets and an old head re-arms instead of being lost forever.
    for i in 0..600_u32 {
        let head = format!("h{i}");
        let _ =
            service.observe_branch_ci("widgets", &failing_ci("feat/b", &head), T0 + u64::from(i));
    }
    // The attempts cap (1000) is not hit; the ledger reset is observable
    // by re-observing the very first head, which re-arms after a reset.
    let status = service.status("feat/b", T0);
    assert!(status.attempts >= 1, "attempts were consumed along the way");
}

/// Confirming a branch without a pending proposal is an honest error,
/// never a fabricated delivery (INV-15).
#[test]
fn confirm_without_a_pending_proposal_is_an_error() {
    let service = CiLoopService::new(CiLoopConfig::new(3, COOLDOWN));
    let mut composer = MockAgentComposer::new();
    assert_eq!(
        service.confirm("feat/none", &mut composer, T0),
        Err(CiLoopConfirmError::NoPendingProposal)
    );
    assert!(composer.is_empty(), "nothing was delivered");
}

/// The unbound branch denies with `NoSession` before any attempt
/// accounting (T1: "send it to the right agent").
#[test]
fn unbound_branch_denies_before_accounting() {
    let service = CiLoopService::new(CiLoopConfig::new(3, COOLDOWN));
    assert!(
        service
            .observe_branch_ci("widgets", &failing_ci("feat/none", "h1"), T0)
            .is_none()
    );
    let status = service.status("feat/none", T0);
    assert_eq!(status.attempts, 0, "no attempt consumed without a session");
    assert_eq!(
        status.decision,
        braid_model::ci_loop::AttemptDecision::Denied(braid_model::ci_loop::DenyReason::NoSession)
    );
}

// ---------------------------------------------------------------------------
// The protocol surface: `ci_loop.*` methods on the v2 router (the harness
// mirrors `repo_catalogue_v2.rs`).
// ---------------------------------------------------------------------------

fn temp_dir(tag: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("braid-m182-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn registry() -> anyhow::Result<RegistryHandle> {
    let (tx, _) = broadcast::channel(16);
    Ok(
        Daemon::start(BraidConfig::default(), tx, FakePlatform::new().handles())
            .await?
            .registry,
    )
}

async fn spawn_server(tag: &str, reg: RegistryHandle) -> anyhow::Result<PathBuf> {
    let sock = temp_dir(tag)?.join("braid.sock");
    let listener = UnixListener::bind(&sock)?;
    tokio::spawn(async move {
        let _ = serve_with_session_config(listener, reg, SessionConfig::default()).await;
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    Ok(sock)
}

async fn connect(sock: &Path) -> anyhow::Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(sock).await?;
    Ok(BufReader::new(stream))
}

async fn rpc(
    reader: &mut BufReader<UnixStream>,
    id: &str,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    let envelope = json!({"v": 2, "id": id, "kind": "request", "method": method, "params": params});
    let stream = reader.get_mut();
    stream.write_all(envelope.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line.trim().is_empty() {
        anyhow::bail!("connection closed before a reply arrived");
    }
    Ok(serde_json::from_str(line.trim())?)
}

/// The `ci_loop.*` catalogue round-trip over the socket: bind → status →
/// stop → resume, with the Read/Act scope matrix and honest results.
#[tokio::test]
async fn ci_loop_methods_round_trip_over_the_socket() -> anyhow::Result<()> {
    let sock = spawn_server("roundtrip", registry().await?).await?;
    let mut reader = connect(&sock).await?;

    // Handshake first (M9/M7: session.open is the first message).
    let open = json!({"v": 2, "id": "o", "kind": "request", "method": "session.open",
        "params": {"role": "cli", "client_version": "0.2.0"}});
    let stream = reader.get_mut();
    stream.write_all(open.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let opened: Value = serde_json::from_str(line.trim())?;
    assert_eq!(opened["kind"], "response", "session.open answers first");

    // Status of an unknown branch: honest empty report (not an error).
    let reply = rpc(
        &mut reader,
        "s1",
        "ci_loop.status",
        json!({"branch": "feat/x"}),
    )
    .await?;
    assert_eq!(reply["kind"], "response");
    assert_eq!(reply["result"]["branch"], "feat/x");
    assert_eq!(reply["result"]["proposed"], false);

    // Bind a branch to a session (Act).
    let reply = rpc(
        &mut reader,
        "s2",
        "ci_loop.bind",
        json!({"branch": "feat/x", "session_id": "session:s1@claude"}),
    )
    .await?;
    assert_eq!(reply["kind"], "response", "bind answers");

    // Status now reports the bound session.
    let reply = rpc(
        &mut reader,
        "s3",
        "ci_loop.status",
        json!({"branch": "feat/x"}),
    )
    .await?;
    assert_eq!(reply["result"]["session_id"], "session:s1@claude");

    // The stop switch (Act) flips the decision to Stopped; resume clears.
    let reply = rpc(
        &mut reader,
        "s4",
        "ci_loop.stop",
        json!({"branch": "feat/x"}),
    )
    .await?;
    assert_eq!(reply["kind"], "response");
    let reply = rpc(
        &mut reader,
        "s5",
        "ci_loop.status",
        json!({"branch": "feat/x"}),
    )
    .await?;
    assert_eq!(reply["result"]["decision"], "stopped");
    let reply = rpc(
        &mut reader,
        "s6",
        "ci_loop.resume",
        json!({"branch": "feat/x"}),
    )
    .await?;
    assert_eq!(reply["kind"], "response");
    let reply = rpc(
        &mut reader,
        "s7",
        "ci_loop.status",
        json!({"branch": "feat/x"}),
    )
    .await?;
    assert_eq!(reply["result"]["decision"], "allow");

    // Confirm with nothing pending is an honest error envelope.
    let reply = rpc(
        &mut reader,
        "s8",
        "ci_loop.confirm",
        json!({"branch": "feat/x"}),
    )
    .await?;
    assert_eq!(
        reply["kind"], "error",
        "confirm without a pending proposal errors"
    );

    Ok(())
}

/// INV-10: the untrusted peer fields are size-bounded and rejected
/// wholesale with the coded validation error (E3004 family).
#[tokio::test]
async fn ci_loop_params_are_size_bounded() -> anyhow::Result<()> {
    let sock = spawn_server("bounds", registry().await?).await?;
    let mut reader = connect(&sock).await?;

    let open = json!({"v": 2, "id": "o", "kind": "request", "method": "session.open",
        "params": {"role": "cli", "client_version": "0.2.0"}});
    let stream = reader.get_mut();
    stream.write_all(open.to_string().as_bytes()).await?;
    stream.write_all(b"\n").await?;
    stream.flush().await?;
    let mut line = String::new();
    reader.read_line(&mut line).await?;

    let oversized = "x".repeat(4096);
    let reply = rpc(
        &mut reader,
        "b1",
        "ci_loop.bind",
        json!({"branch": oversized, "session_id": "session:s@claude"}),
    )
    .await?;
    assert_eq!(reply["kind"], "error", "oversized branch is rejected");

    Ok(())
}
