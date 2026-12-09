//! M80 example (`docs/milestones/M80.md`): the issue and ticket linking
//! seam. Spawns a local HTTP mock that answers like GitHub (repo info,
//! one issue by number), creates a real repository whose branch/commit
//! reference `#123` and `ABC-123`, then runs the real forge worker
//! refresh with the `[issue_links]` gate enabled and prints the dashboard
//! payload the cockpit renders ("branch → issue → title + state"). The
//! offline half runs too: the key parse and the matcher's issue-key
//! signal. Run with
//! `cargo run -p braid-git --example issue_links_demo`.

use anyhow::Context as _;
use braid_git::forge_github::GithubForge;
use braid_git::forge_worker::{ForgeRefresher, issue_link_payloads, set_issue_link_settings};
use braid_model::issues::{IssueKey, IssueLinkConfig, IssueSystem};
use braid_model::match_v2::issue_key_prefixes;
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

fn json_response(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// Answers repo-info and issue-123 like the GitHub REST surface.
async fn serve_mock(listener: TcpListener) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            break;
        };
        tokio::spawn(async move {
            let (reader, mut writer) = tokio::io::split(stream);
            let mut reader = BufReader::new(reader);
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
            let body = if path == "/repos/acme/checkout" {
                String::from(
                    r#"{"default_branch":"main","html_url":"https://github.com/acme/checkout"}"#,
                )
            } else if path == "/repos/acme/checkout/issues/123" {
                String::from(
                    r#"{"number":123,"title":"Checkout crashes on empty cart","state":"open","html_url":"https://github.com/acme/checkout/issues/123"}"#,
                )
            } else {
                String::from("[]")
            };
            let _ = writer.write_all(&json_response(&body)).await;
            let _ = writer.flush().await;
        });
    }
}

/// Creates a repository whose HEAD commit references both a GitHub issue
/// and a tracker key (M80 T1's two shapes).
fn build_repo(path: &std::path::Path, origin: &str) -> anyhow::Result<()> {
    std::fs::create_dir_all(path)?;
    std::fs::write(path.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 6] = [
        &["init", "-b", "feat/ABC-123-x"],
        &["config", "user.email", "demo@contextbraid.dev"],
        &["config", "user.name", "Demo"],
        &["add", "."],
        &["commit", "-m", "feat: seed, closes #123 for ABC-123"],
        &["remote", "add", "origin", origin],
    ];
    for args in steps {
        let out = Command::new("git").args(args).current_dir(path).output()?;
        if !out.status.success() {
            anyhow::bail!(
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("mock forge bind")?;
    let base = format!("http://{}", listener.local_addr()?);
    tokio::spawn(serve_mock(listener));

    println!("== M80 issue and ticket linking demo ==");
    println!("mock forge: {base}");

    // T1: the pure parse — branch, commit subject, configured prefixes.
    let cfg = IssueLinkConfig::default();
    let keys = braid_model::issues::parse_issue_keys("feat/ABC-123-x", &cfg);
    println!(
        "parse branch   : {:?}",
        keys.iter()
            .map(|k| (k.system.as_str(), k.key.as_str()))
            .collect::<Vec<_>>()
    );
    println!(
        "key prefixes   : {:?}  (the matching signal's input, T3)",
        issue_key_prefixes("feat/ABC-123-x", &cfg)
    );
    let custom = IssueLinkConfig {
        enabled: true,
        custom_prefixes: vec!["ops".to_string()],
        ..IssueLinkConfig::default()
    };
    println!(
        "custom pattern : ops-42 -> {:?}",
        braid_model::issues::parse_issue_keys("ops-42 rotate logs", &custom)
    );

    // The repo whose branch/commit reference the issues.
    let repo_dir = tempfile::tempdir()?;
    let origin = format!("{base}/acme/checkout.git");
    build_repo(repo_dir.path(), &origin)?;

    // T2: the enabled gate fetches title/state through the real provider.
    set_issue_link_settings(&IssueLinkConfig {
        enabled: true,
        ..IssueLinkConfig::default()
    });
    let refresher = ForgeRefresher::new(Arc::new(GithubForge::new(&base)));
    let payloads = refresher
        .refresh_branch_issues(repo_dir.path())
        .await
        .context("refresh branch issues")?;
    set_issue_link_settings(&IssueLinkConfig::default());

    println!(
        "\nrefresh with the gate enabled ({} payload):",
        payloads.len()
    );
    for payload in &payloads {
        println!(
            "  [{}] {} — title: {:?} state: {:?} url: {}",
            payload.system, payload.key, payload.title, payload.state, payload.url
        );
        if payload.title.is_empty() {
            println!("      (no connector configured for this tracker: key-only, INV-15)");
        }
    }

    // A2: the gate off by default fetches nothing.
    let silent = refresher.refresh_branch_issues(repo_dir.path()).await?;
    println!(
        "\nrefresh with the gate off (A2): {} payload, no fetch",
        silent.len()
    );

    // T3: the pure payload conversion the bench pins.
    let mut fetched = BTreeMap::new();
    let keys = vec![IssueKey {
        system: IssueSystem::GitHub,
        key: "#123".to_string(),
    }];
    let rendered = issue_link_payloads(&keys, &fetched);
    println!(
        "\npure conversion of an unfetched key: {} (key-only surfaces, INV-15)",
        rendered.len()
    );
    fetched.insert(
        "#123".to_string(),
        braid_git::forge::ForgeIssue {
            number: 123,
            title: "Checkout crashes on empty cart".to_string(),
            html_url: format!("{base}/acme/checkout/issues/123"),
            state: braid_git::forge::ForgeIssueState::Open,
        },
    );
    for payload in issue_link_payloads(&keys, &fetched) {
        println!(
            "  rendered: [{}] {} ({})",
            payload.system, payload.key, payload.state
        );
    }
    Ok(())
}
