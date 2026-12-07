//! M73 demo (`docs/milestones/M73.md`): a local HTTP mock stands in for the
//! GitHub API while the real [`GithubForge`] client resolves the default
//! branch, the branch CI rollup and the merged receipts — then the `ETag`
//! cache turns the second round into a 304 that costs no budget (A3).
//!
//! Run: `cargo run -p braid-git --example forge_demo`

use std::fmt::Write as _;

use braid_git::forge::{Forge, ForgeRepoRef};
use braid_git::forge_github::GithubForge;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

fn repo_body() -> &'static str {
    "{\"default_branch\":\"trunk\",\"html_url\":\"https://github.com/o/r\",\"full_name\":\"o/r\"}"
}

fn pulls_body() -> &'static str {
    "[{\"number\":7,\"title\":\"feat: trunk rollup\",\"html_url\":\"https://github.com/o/r/7\",\"merged_at\":\"2026-12-01T00:00:00Z\"}]"
}

fn status_body() -> &'static str {
    "{\"state\":\"success\"}"
}

/// One deterministic mock answer: the repo endpoint carries an `ETag`, and a
/// matching `If-None-Match` is answered 304 (A3 evidence).
fn respond(path: &str, if_none_match: Option<&str>) -> Vec<u8> {
    let (status, body, etag) = if path.starts_with("/repos/o/r/commits/") {
        ("200 OK", status_body(), None)
    } else if path.starts_with("/repos/o/r/pulls") {
        ("200 OK", pulls_body(), None)
    } else if path.starts_with("/repos/o/r") {
        ("200 OK", repo_body(), Some("\"v1\""))
    } else {
        ("404 Not Found", "{\"message\":\"nope\"}", None)
    };
    if let (Some(etag), Some(inm)) = (etag, if_none_match)
        && etag.trim_matches('"') == inm.trim_matches('"')
    {
        return b"HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\n\r\n".to_vec();
    }
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(etag) = etag {
        let _ = write!(head, "ETag: {etag}\r\n");
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    println!("mock forge api at http://{addr}");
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
                let mut if_none_match = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.is_err() || line == "\r\n" {
                        break;
                    }
                    let lower = line.to_lowercase();
                    if let Some(rest) = lower.trim().strip_prefix("if-none-match:") {
                        if_none_match = rest.trim().to_string();
                    }
                }
                let path = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                let conditional = if if_none_match.is_empty() {
                    None
                } else {
                    Some(if_none_match.as_str())
                };
                let response = respond(&path, conditional);
                let _ = reader.get_mut().write_all(&response).await;
                let _ = reader.get_mut().flush().await;
            });
        }
    });

    let forge = GithubForge::new(&format!("http://{addr}"));
    let repo = ForgeRepoRef {
        host: format!("{addr}"),
        owner: "o".to_string(),
        repo: "r".to_string(),
    };

    let info = forge.repo_info(&repo).await?;
    println!(
        "repo_info: default_branch={} html_url={}",
        info.default_branch, info.html_url
    );
    let branch = forge.default_branch(&repo).await?;
    println!("default_branch: {branch} (A2: not a hard-wired main)");
    let checks = forge.branch_checks(&repo, &branch).await?;
    println!("branch_checks({branch}): {}", checks.state);
    let prs = forge.pull_requests(&repo, &branch).await?;
    println!("pull_requests: {} merged receipt(s)", prs.len());

    let used_before = forge.budget_used();
    let info_again = forge.repo_info(&repo).await?;
    println!(
        "etag re-request: default_branch={} budget_used {used_before} -> {} (A3: the 304 is free)",
        info_again.default_branch,
        forge.budget_used()
    );
    Ok(())
}
