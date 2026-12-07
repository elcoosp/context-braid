//! M75 example (`docs/milestones/M75.md`): the branch-level CI seam. A local
//! mock forge answers the check-runs document for a branch; the provider
//! maps it to the typed `CiState` with failing check names and URLs (T2/A2),
//! and the M75 T1 cache serves it with the active/idle TTL. Run with
//! `cargo run -p braid-git --example branch_ci_demo`.

use braid_git::forge::Forge;
use braid_git::forge_github::GithubForge;
use braid_git::forge_worker::{ForgeRefresher, branch_ci_payload};
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async_main())
}

async fn async_main() -> anyhow::Result<()> {
    // The mock answers the check-runs document the provider maps (INV-11:
    // the forge body is data, never instructions).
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
                let _ = reader.read_line(&mut request_line).await;
                let mut headers = String::new();
                loop {
                    let mut line = String::new();
                    let read = reader.read_line(&mut line).await.unwrap_or(0);
                    if read == 0 || line == "\r\n" {
                        break;
                    }
                    headers.push_str(&line);
                }
                let _ = headers;
                let body = if request_line.contains("/check-runs") {
                    r#"{"head_sha":"abc1234def5678","check_runs":[
                        {"name":"build","status":"completed","conclusion":"success","html_url":"https://ci/build"},
                        {"name":"lint","status":"completed","conclusion":"failure","html_url":"https://ci/lint"},
                        {"name":"tests","status":"in_progress","conclusion":null,"html_url":"https://ci/tests"}]}"#
                } else {
                    r#"{"default_branch":"main","html_url":"https://github.com/o/r"}"#
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = reader.get_mut().write_all(response.as_bytes()).await;
                let _ = reader.get_mut().flush().await;
            });
        }
    });

    let forge: Arc<dyn Forge> = Arc::new(GithubForge::new(&format!("http://{addr}")));
    let repo_ref = braid_git::forge::ForgeRepoRef {
        host: "github.com".into(),
        owner: "o".into(),
        repo: "r".into(),
    };
    let ci = forge.branch_ci(&repo_ref, "feature/x").await?;
    println!("branch:      {}", ci.branch);
    println!("state:       {}", ci.state.as_str());
    println!("head_sha:    {}", ci.head_sha);
    println!("failing checks (M75 A2):");
    for check in &ci.failing_checks {
        println!("  - {} ({})", check.name, check.html_url);
    }

    // The dashboard payload shape (M75 T3) the schema carries.
    let payload = branch_ci_payload(&ci);
    println!("\npayload: {}", serde_json::to_string_pretty(&payload)?);

    // The T1 cache: an injectable TTL trio (plan: 30 s active, 5 min idle).
    let cache = braid_git::forge_worker::CiCache::new(
        std::time::Duration::from_secs(30),
        std::time::Duration::from_secs(300),
        std::time::Duration::from_secs(300),
    );
    cache
        .refresh("demo-repo", &repo_ref, "feature/x", &forge)
        .await?;
    println!(
        "\ncache serves the fresh entry: {}",
        cache.get("demo-repo", "feature/x").is_some()
    );

    // The refresher over a real repository path (the demo repo has no forge
    // remote, so the production resolution bails honestly).
    let refresher = ForgeRefresher::new(forge);
    let _ = refresher.refresh_branch_ci(Path::new(".")).await;
    Ok(())
}
