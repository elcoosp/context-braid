//! M80 — issue and ticket linking (`docs/milestones/M80.md`): the forge
//! fetch half, tested against the same hand-rolled local HTTP mock as the
//! M73 GitHub suite (deterministic, no live service).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M80 T2** — "Fetch read-only issue title/state from GitHub/GitLab;
//!   optional Linear/Jira connectors with user tokens."
//! - **M80 A1** — "A branch `feat/ABC-123-x` shows the issue title and
//!   state when configured."
//! - **M80 A2** — "Connectors are optional and off by default."

use braid_git::forge::{Forge, ForgeError, ForgeIssueState, ForgeRepoRef};
use braid_git::forge_github::{ForgeConfig, GithubForge};
use braid_git::forge_gitlab::GitlabForge;
use braid_git::forge_worker::{ForgeRefresher, cached_branch_issues};
use braid_git::issue_connectors::IssueConnector;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The responder signature: `(request path, raw headers) -> full response
/// bytes` (the M73 harness convention).
type Responder = Arc<dyn Fn(&str, &str) -> Vec<u8> + Send + Sync>;

/// A tiny deterministic HTTP/1.1 mock: routes are matched by path prefix
/// and answered with the pre-built response bytes.
struct MockForge {
    addr: String,
    hits: Arc<AtomicUsize>,
}

impl MockForge {
    async fn spawn(answer: Responder) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let hit_counter = Arc::clone(&hits);
        // The accept loop runs detached: the test process outlives it and
        // the listener dies with the task at process exit.
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let answer = Arc::clone(&answer);
                let hits = Arc::clone(&hit_counter);
                tokio::spawn(async move {
                    let () = serve_one(stream, answer, hits).await;
                });
            }
        });
        Ok(Self { addr, hits })
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

async fn serve_one(stream: TcpStream, answer: Responder, hits: Arc<AtomicUsize>) {
    let (reader, mut writer) = tokio::io::split(stream);
    let mut buf = BufReader::new(reader);
    let mut request_line = String::new();
    if buf.read_line(&mut request_line).await.is_err() {
        return;
    }
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        match buf.read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if let Some(len) = line
                    .to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .and_then(|rest| rest.trim().parse::<usize>().ok())
                {
                    content_length = len;
                }
                if line == "\r\n" || line == "\n" {
                    break;
                }
            }
        }
    }
    if content_length > 0 {
        let mut body = vec![0u8; content_length];
        if tokio::io::AsyncReadExt::read_exact(&mut buf, &mut body)
            .await
            .is_err()
        {
            return;
        }
    }
    let mut parts = request_line.split_whitespace();
    let _method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default().to_string();
    hits.fetch_add(1, Ordering::SeqCst);
    let response = answer(&path, "");
    let _ = writer.write_all(&response).await;
    let _ = writer.flush().await;
}

fn http_ok(body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// The GitHub REST shape of one issue (title + state, M80 T2).
fn github_issue_json(number: u64, title: &str, state: &str) -> String {
    format!(
        r#"{{"number": {number}, "title": "{title}", "state": "{state}", "html_url": "https://github.com/acme/checkout/issues/{number}"}}"#
    )
}

/// The GitLab REST shape of one issue (title + state, M80 T2).
fn gitlab_issue_json(iid: u64, title: &str, state: &str) -> String {
    format!(
        r#"{{"iid": {iid}, "title": "{title}", "state": "{state}", "web_url": "https://gitlab.com/acme/checkout/-/issues/{iid}"}}"#
    )
}

fn repo_ref() -> ForgeRepoRef {
    ForgeRepoRef {
        host: "github.com".to_string(),
        owner: "acme".to_string(),
        repo: "checkout".to_string(),
    }
}

/// M80 T2/A1: the GitHub provider answers the single-issue fetch with the
/// issue title and its open/closed state.
#[tokio::test]
async fn github_issue_fetch_returns_title_and_state() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _| {
        if path == "/repos/acme/checkout/issues/123" {
            http_ok(&github_issue_json(
                123,
                "Checkout crashes on empty cart",
                "closed",
            ))
        } else {
            http_ok("[]")
        }
    }))
    .await?;
    let forge = GithubForge::new(&mock.base());
    let issue = forge.issue(&repo_ref(), 123).await?;
    assert_eq!(issue.number, 123);
    assert_eq!(issue.title, "Checkout crashes on empty cart");
    assert_eq!(issue.state, ForgeIssueState::Closed);
    assert_eq!(
        issue.html_url,
        "https://github.com/acme/checkout/issues/123"
    );
    Ok(())
}

/// M80 T2: the GitLab provider answers the same verb for its project-scoped
/// endpoint (`state: opened` maps onto [`ForgeIssueState::Open`]).
#[tokio::test]
async fn gitlab_issue_fetch_returns_title_and_state() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _| {
        if path.starts_with("/projects/acme%2Fcheckout/issues/7") {
            http_ok(&gitlab_issue_json(
                7,
                "Cart total ignores coupons",
                "opened",
            ))
        } else {
            http_ok("[]")
        }
    }))
    .await?;
    let forge = GitlabForge::with_token(
        &mock.base(),
        &ForgeConfig::default(),
        Some(braid_git::vault::ResolvedCredential {
            token: "t".to_string(),
            source: braid_git::vault::CredentialSource::EnvVar("GITLAB_TOKEN"),
        }),
    );
    let gitlab_ref = ForgeRepoRef {
        host: "gitlab.com".to_string(),
        owner: "acme".to_string(),
        repo: "checkout".to_string(),
    };
    let issue = forge.issue(&gitlab_ref, 7).await?;
    assert_eq!(issue.title, "Cart total ignores coupons");
    assert_eq!(issue.state, ForgeIssueState::Open);
    Ok(())
}

/// M80 T2/A2: a provider without the verb answers the typed
/// `Unsupported` error — a declaration, never a guess (INV-15); the
/// conformance suite gates on the declared capability.
#[test]
fn issue_fetch_capability_is_declared() {
    let caps = GithubForge::new("http://127.0.0.1:9").capabilities();
    assert!(
        caps.supports(braid_git::forge_capabilities::ForgeCapability::IssueFetch),
        "GitHub declares the M80 issue fetch"
    );
}

/// M80 T2: the optional Linear connector fetches title/state with the
/// user's token (GraphQL over the configured base; off unless configured).
#[tokio::test]
async fn linear_connector_fetches_title_and_state() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| {
        if path == "/graphql" {
            http_ok(r#"{"data":{"issue":{"title":"Fix coupon math","state":{"name":"Done"}}}}"#)
        } else {
            http_ok("{}")
        }
    }))
    .await?;
    let connector = braid_git::issue_connectors::LinearConnector::new(&mock.base(), "lin_tok");
    let issue = connector.fetch("ABC-123").await?;
    assert_eq!(issue.title, "Fix coupon math");
    assert_eq!(
        issue.state,
        ForgeIssueState::Closed,
        "Linear Done maps closed"
    );
    Ok(())
}

/// M80 T2: the optional Jira connector fetches title/state over its REST
/// API with the user's token (Bearer; off unless configured).
#[tokio::test]
async fn jira_connector_fetches_title_and_state() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _| {
        if path == "/rest/api/2/issue/PROJ-7" {
            http_ok(
                r#"{"key":"PROJ-7","fields":{"summary":"Checkout crash","status":{"name":"Open"},"issuetype":{"name":"Bug"},"self":"http://x"}}"#,
            )
        } else {
            http_ok("{}")
        }
    }))
    .await?;
    let connector = braid_git::issue_connectors::JiraConnector::new(&mock.base(), "jira_tok");
    let issue = connector.fetch("PROJ-7").await?;
    assert_eq!(issue.title, "Checkout crash");
    assert_eq!(issue.state, ForgeIssueState::Open);
    Ok(())
}

/// A repo fixture for the refresh-path test: a real git repo with an
/// `origin` remote the registry maps onto the mock.
mod fixture {
    use anyhow::{Result, ensure};
    use std::path::Path;
    use std::process::Command;

    /// Creates a minimal repo with a `feat/ABC-123-x` branch (M80 A1's
    /// literal shape) and an origin remote.
    pub fn repo_with_issue_branch(dir: &Path, origin_url: &str) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("seed.txt"), "seed\n")?;
        let steps: [&[&str]; 7] = [
            &["init", "-b", "feat/ABC-123-x"],
            &["config", "user.email", "ci@contextbraid.dev"],
            &["config", "user.name", "CI"],
            &["add", "."],
            &["commit", "-m", "feat: seed, closes #123 for ABC-123"],
            &["remote", "add", "origin", origin_url],
            &["update-ref", "refs/remotes/origin/feat/ABC-123-x", "HEAD"],
        ];
        for args in steps {
            let out = Command::new("git").args(args).current_dir(dir).output()?;
            ensure!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(())
    }
}

/// M80 A1 end-to-end over the worker cache: a repository checked out on
/// `feat/ABC-123-x` with the issue-link gate **enabled** refreshes the
/// linked issue through the forge and the cached payload carries the
/// title and the state.
#[tokio::test]
async fn refresh_branch_issues_fetches_linked_issue_when_enabled() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _| {
        if path == "/repos/acme/checkout/issues/123" {
            http_ok(&github_issue_json(
                123,
                "Checkout crashes on empty cart",
                "open",
            ))
        } else if path == "/repos/acme/checkout" {
            http_ok(r#"{"default_branch":"main","html_url":"https://github.com/acme/checkout"}"#)
        } else {
            http_ok("[]")
        }
    }))
    .await?;
    let repo_dir = tempfile::tempdir()?;
    fixture::repo_with_issue_branch(
        repo_dir.path(),
        &format!("{}/acme/checkout.git", mock.base()),
    )?;
    let refresher = ForgeRefresher::new(Arc::new(GithubForge::new(&mock.base())));
    let repo_key = repo_dir.path().to_string_lossy().into_owned();
    braid_git::forge_worker::set_issue_link_settings(&braid_model::issues::IssueLinkConfig {
        enabled: true,
        ..braid_model::issues::IssueLinkConfig::default()
    });
    let result = refresher.refresh_branch_issues(repo_dir.path()).await;
    braid_git::forge_worker::set_issue_link_settings(
        &braid_model::issues::IssueLinkConfig::default(),
    );
    let payloads = result?;
    assert_eq!(
        payloads.len(),
        2,
        "the branch/commit keys: #123 (fetched) and ABC-123 (key-only)"
    );
    let github = &payloads[0];
    assert_eq!(github.key, "#123", "the commit message's #123 key");
    assert_eq!(github.title, "Checkout crashes on empty cart");
    assert_eq!(github.state, "open");
    let linear = &payloads[1];
    assert_eq!(linear.key, "ABC-123");
    assert_eq!(linear.system, "linear");
    assert_eq!(
        linear.title, "",
        "no Linear connector configured: the key surfaces key-only (INV-15)"
    );
    assert_eq!(
        cached_branch_issues(&repo_key).len(),
        2,
        "the cached answer rides the production cache"
    );
    assert!(mock.hits() >= 1, "the enabled gate fetched from the forge");
    Ok(())
}

/// M80 A2: with the gate **off by default** the same repository refreshes
/// nothing — zero forge hits, an empty payload list (honest absence, INV-15).
#[tokio::test]
async fn disabled_gate_fetches_nothing() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|_, _| http_ok("[]"))).await?;
    let repo_dir = tempfile::tempdir()?;
    fixture::repo_with_issue_branch(
        repo_dir.path(),
        &format!("{}/acme/checkout.git", mock.base()),
    )?;
    braid_git::forge_worker::set_issue_link_settings(
        &braid_model::issues::IssueLinkConfig::default(),
    );
    let refresher = ForgeRefresher::new(Arc::new(GithubForge::new(&mock.base())));
    let payloads = refresher.refresh_branch_issues(repo_dir.path()).await?;
    assert!(
        payloads.is_empty(),
        "M80 A2: the off-by-default gate fetches nothing"
    );
    assert_eq!(mock.hits(), 0, "no forge traffic while the gate is off");
    Ok(())
}

/// The typed taxonomy survives the fetch path: a 404 becomes
/// `ForgeError::NotFound` (M80 rides the M73 error contract).
#[tokio::test]
async fn missing_issue_answers_not_found() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|_, _| {
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
    }))
    .await?;
    let forge = GithubForge::new(&mock.base());
    let err = forge.issue(&repo_ref(), 404).await.unwrap_err();
    assert!(matches!(err, ForgeError::NotFound(_)), "got {err:?}");
    Ok(())
}
