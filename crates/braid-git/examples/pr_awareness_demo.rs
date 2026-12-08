//! M76 example (`docs/milestones/M76.md`): the pull-request awareness seam.
//! Spawns a local HTTP mock that answers like GitHub (PR list by head
//! branch, reviews, GraphQL threads), runs the real provider + worker
//! refresh twice against it — first sight (baseline) and the approval
//! transition — and prints the derived events plus the dashboard payload.
//! Run with
//! `cargo run -p braid-git --example pr_awareness_demo`.

use anyhow::Context as _;
use braid_git::forge::{Forge, ForgeRepoRef};
use braid_git::forge_github::{ForgeConfig, GithubForge};
use braid_git::forge_worker::{ForgeRefresher, pr_payload};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

fn json_response(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

async fn serve_mock(listener: TcpListener, reviews_seen: Arc<AtomicUsize>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            break;
        };
        let reviews_seen = Arc::clone(&reviews_seen);
        tokio::spawn(async move {
            let mut reader = BufReader::new(stream);
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).await.is_err() {
                return;
            }
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_err() || line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let path = request_line
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let body = if path.contains("/pulls?") {
                json_response(
                    r#"[{"number": 12, "title": "Add PR awareness", "state": "open", "draft": false,
                        "html_url": "https://github.com/acme/widgets/pull/12", "merged_at": null,
                        "mergeable": true, "mergeable_state": "clean",
                        "labels": [{"name": "agent"}], "requested_reviewers": [{"login": "octo"}],
                        "head": {"ref": "feature/x"}}]"#,
                )
            } else if path.contains("/reviews") {
                let call = reviews_seen.fetch_add(1, Ordering::Relaxed);
                if call == 0 {
                    json_response("[]")
                } else {
                    json_response(r#"[{"id": 9, "user": {"login": "ada"}, "state": "APPROVED"}]"#)
                }
            } else if path.contains("/graphql") {
                json_response(
                    r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[{"isResolved":false},{"isResolved":true}]}}}}}"#,
                )
            } else {
                json_response("[]")
            };
            let mut socket = reader.into_inner();
            let _ = socket.write_all(&body).await;
            let _ = socket.flush().await;
        });
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("mock listener")?;
    let addr = listener.local_addr().context("mock addr")?;
    tokio::spawn(serve_mock(listener, Arc::new(AtomicUsize::new(0))));

    let config = ForgeConfig {
        request_timeout: Duration::from_secs(5),
        ..ForgeConfig::default()
    };
    let forge: Arc<dyn Forge> =
        Arc::new(GithubForge::with_config(&format!("http://{addr}"), &config));
    let repo_ref = ForgeRepoRef {
        host: "github.com".into(),
        owner: "acme".into(),
        repo: "widgets".into(),
    };
    let scratch = tempfile::Builder::new()
        .prefix("m76-demo-repo-")
        .tempdir()
        .context("scratch repo")?;
    let repo_path = scratch.path().to_path_buf();

    let refresher = ForgeRefresher::new(Arc::clone(&forge));
    println!("baseline refresh (first sight):");
    let baseline = refresher
        .refresh_pr_with(&repo_path, &repo_ref, "feature/x", &forge)
        .await
        .context("baseline refresh")?;
    println!(
        "  events: {:?} (first sight is the baseline)",
        baseline.len()
    );

    println!("second refresh (an approval lands on the PR):");
    let events = refresher
        .refresh_pr_with(&repo_path, &repo_ref, "feature/x", &forge)
        .await
        .context("refresh with approval")?;
    for event in &events {
        println!("  event {} ({:?})", event.id, event.kind);
    }

    // The dashboard payload the cockpit renders (the cache serves it).
    let cached = braid_git::forge_worker::cached_branch_pr(&repo_path.to_string_lossy())
        .ok_or_else(|| anyhow::anyhow!("cached PR after refresh"))?;
    let payload = pr_payload(&cached);
    println!("payload: {} ({})", payload.title, payload.url);
    println!(
        "  state={} review={} merge={} reviewers={:?} labels={:?} unresolved_threads={:?}",
        payload.state,
        payload.review_decision,
        payload.merge_state,
        payload.requested_reviewers,
        payload.labels,
        payload.unresolved_threads,
    );
    Ok(())
}
