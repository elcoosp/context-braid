//! M78 demo (`docs/milestones/M78.md`): a local HTTP mock stands in for a
//! self-managed GitLab instance while the real [`GitlabForge`] resolves the
//! default branch, the branch CI (with failed job names), the merged
//! receipts and the normalized pipeline runs — the T1/T2 contracts over
//! recorded fixture shapes, observable offline.
//!
//! Run: `cargo run -p braid-git --example gitlab_demo`

use braid_git::forge::{Forge, ForgeRepoRef};
use braid_git::forge_gitlab::GitlabForge;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const PROJECT_BODY: &str =
    r#"{"id":42,"default_branch":"trunk","web_url":"https://gitlab.acme.dev/team/repo"}"#;

const PIPELINES_BODY: &str = r#"[{"id":9001,"iid":11,"project_id":42,"status":"failed","ref":"feature/x","sha":"abc123","web_url":"https://gitlab.acme.dev/team/repo/-/pipelines/9001"}]"#;

const JOBS_BODY: &str = r#"[{"id":1,"name":"lint","status":"failed","stage":"test","web_url":"https://gitlab.acme.dev/team/repo/-/jobs/1"},{"id":2,"name":"tests","status":"success","stage":"test","web_url":"https://gitlab.acme.dev/team/repo/-/jobs/2"}]"#;

const MERGED_BODY: &str = r#"[{"iid":7,"title":"feat: trunk rollup","web_url":"https://gitlab.acme.dev/team/repo/-/merge_requests/7","state":"merged","merged_at":"2026-12-01T00:00:00Z","author":{"username":"alice"},"target_branch":"trunk","source_branch":"feature/x"}]"#;

const RUNS_BODY: &str = r#"[{"id":9001,"iid":11,"project_id":42,"status":"failed","ref":"feature/x","sha":"abc123","web_url":"https://gitlab.acme.dev/team/repo/-/pipelines/9001"},{"id":9004,"iid":12,"project_id":42,"status":"running","ref":"feature/x","sha":"abc123","web_url":"https://gitlab.acme.dev/team/repo/-/pipelines/9004"}]"#;

/// One deterministic mock answer: the recorded GitLab REST v4 shapes.
fn respond(path: &str) -> Vec<u8> {
    let project = "/projects/team%2Frepo";
    let (status, body) = if path.starts_with(&format!("{project}/repository/commits/")) {
        ("200 OK", r#"{"status":"failed"}"#)
    } else if path.contains("/pipelines/9001/jobs") {
        ("200 OK", JOBS_BODY)
    } else if path.contains("ref=feature/x") {
        ("200 OK", PIPELINES_BODY)
    } else if path.contains("state=merged") {
        ("200 OK", MERGED_BODY)
    } else if path.contains("/pipelines?") {
        ("200 OK", RUNS_BODY)
    } else if path == project {
        ("200 OK", PROJECT_BODY)
    } else {
        ("404 Not Found", "{\"message\":\"nope\"}")
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut reader = BufReader::new(stream);
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).await.is_err() {
                    return;
                }
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.is_err() || line == "\r\n" {
                        break;
                    }
                }
                let path = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                let body = respond(&path);
                let writer = reader.get_mut();
                let _ = writer.write_all(&body).await;
                let _ = writer.flush().await;
            });
        }
    });

    // M78 T1: a custom base URL — here the mock playing the self-managed
    // instance (`https://gitlab.acme.dev/api/v4` in production; a private
    // CA rides `GitlabForge::with_custom_ca`, M78 A2).
    let forge = GitlabForge::new(&format!("http://{addr}"));
    let repo = ForgeRepoRef {
        host: "gitlab.acme.dev".to_string(),
        owner: "team".to_string(),
        repo: "repo".to_string(),
    };

    let info = forge.repo_info(&repo).await?;
    println!("default branch: {}", info.default_branch);

    let ci = forge.branch_ci(&repo, "feature/x").await?;
    println!("branch CI: {} @ {}", ci.state.as_str(), ci.head_sha);
    for check in &ci.failing_checks {
        println!("  failed job: {} ({})", check.name, check.html_url);
    }

    let receipts = forge.pull_requests(&repo, "trunk").await?;
    for receipt in &receipts {
        println!(
            "merged receipt: !{} by {} ({})",
            receipt.number, receipt.author, receipt.title
        );
    }

    let runs = forge.workflow_runs(&repo, "feature/x").await?;
    for run in &runs {
        println!(
            "pipeline {}: status={} conclusion={}",
            run.id, run.status, run.conclusion
        );
    }

    Ok(())
}
