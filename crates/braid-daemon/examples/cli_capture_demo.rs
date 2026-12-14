//! M153 demo — CLI turn-boundary capture
//! (`docs/milestones/M153.md`): builds a real temporary git repository,
//! simulates one CLI agent turn (anchor at the turn start, an edit, a
//! commit, the turn boundary), runs the capture end-to-end against the
//! artifact service and prints the resulting artifact, its provenance and
//! the T2 commit links.
//!
//! Run with:
//! ```
//! cargo run -p braid-daemon --example cli_capture_demo
//! ```

use braid_daemon::cli_capture::{
    CaptureDecision, CliCapturePolicy, CliCaptureState, CliTurnSignal, handle_turn_signal,
};
use braid_git::cli_capture::{CaptureCaps, capture_turn, head_sha};
use braid_model::artifact::ArtifactKind;
use braid_store::InMemoryStore;
use braid_store::artifacts::{ArtifactService, NoopOpener};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(ok, "git {args:?} failed in {}", dir.display());
}

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .map_err(|err| anyhow::anyhow!("building the demo runtime: {err}"))?;
    // The fixture: one seeded repository (the real-git-CLI convention).
    let root = tempfile::TempDir::new()?;
    let repo = root.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.email", "demo@contextbraid.dev"]);
    git(&repo, &["config", "user.name", "Demo"]);
    std::fs::write(repo.join("README.md"), "# demo\n")?;
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "feat: seed"]);
    let seed = head_sha(&repo)?;
    println!("fixture repository: {}", repo.display());
    println!("session base (seed): {seed}");

    // The capture seam over the in-memory store and a temp CAS root.
    let cas = root.path().join("cas");
    let service = Arc::new(ArtifactService::new(
        &cas,
        Arc::new(Mutex::new(Box::new(InMemoryStore::new()))),
        None,
        Arc::new(NoopOpener),
    )?);
    let mut state = CliCaptureState::new();
    let policy = CliCapturePolicy::default();

    // Turn start: the anchor sighting (the ASP Working report's twin).
    let anchor = CliTurnSignal {
        session_id: "demo-session".to_string(),
        agent: "codex-cli".to_string(),
        repo: repo.clone(),
        branch: Some("main".to_string()),
        boundary: false,
        at_ms: 1_000,
    };
    let decision = runtime.block_on(handle_turn_signal(&service, &mut state, &policy, &anchor));
    match decision {
        Ok(CaptureDecision::Skip { reason }) => println!("anchor: skipped — {reason}"),
        other => println!("anchor: {other:?}"),
    }

    // The agent's turn: edit one file, add an untracked one, commit, and
    // leave one uncommitted tail behind.
    std::fs::write(repo.join("README.md"), "# demo\n\nedited by the agent\n")?;
    std::fs::write(repo.join("notes.md"), "uncommitted tail\n")?;
    git(&repo, &["add", "README.md"]);
    git(&repo, &["commit", "-m", "feat: agent turn"]);

    // The turn boundary (the session left `Working`): the capture snaps.
    let boundary = CliTurnSignal {
        session_id: "demo-session".to_string(),
        agent: "codex-cli".to_string(),
        repo: repo.clone(),
        branch: Some("main".to_string()),
        boundary: true,
        at_ms: 2_000,
    };
    let decision = runtime.block_on(handle_turn_signal(&service, &mut state, &policy, &boundary));
    match decision {
        Ok(CaptureDecision::Capture(plan)) => {
            println!(
                "boundary: captured {} ({} bytes, truncated: {})",
                plan.artifact_name,
                plan.snapshot.patch.len(),
                plan.snapshot.patch_truncated
            );
            println!("commit links (T2): {} new", plan.new_commits.len());
            for commit in &plan.new_commits {
                println!(
                    "  - {} {}",
                    &commit.sha[..12.min(commit.sha.len())],
                    commit.subject
                );
            }
        }
        Ok(CaptureDecision::Skip { reason }) => println!("boundary: skipped — {reason}"),
        Err(err) => println!("boundary: failed — {err:#}"),
    }

    // The artifact landed in the shared store — the existing
    // review/apply/undo surfaces apply unchanged (the CLI verbs, the
    // inbox).
    let store = service.store();
    let store = store
        .lock()
        .map_err(|_| anyhow::anyhow!("the artifact store lock is poisoned"))?;
    let rows = store.list_artifacts(10)?;
    for row in &rows {
        let Some(document) = service.get(&row.id)? else {
            continue;
        };
        println!(
            "artifact {} kind={} origin={} session={:?} size={}",
            document.id,
            document.kind.as_str(),
            document.provenance.origin.as_str(),
            document.source.session,
            document.size,
        );
        assert_eq!(document.kind, ArtifactKind::Patch);
    }
    let ledger = store.ledger_entries(10)?;
    for entry in &ledger {
        println!("ledger [{}] {}", entry.operation, entry.detail);
    }
    println!("total artifacts: {}", rows.len());

    // A second boundary with a clean tree produces nothing (honest empty).
    let snapshot = capture_turn(&repo, "", &CaptureCaps::default())?;
    println!(
        "clean re-capture: {}",
        if snapshot.is_none() {
            "nothing to snapshot"
        } else {
            "unexpected"
        }
    );
    Ok(())
}
