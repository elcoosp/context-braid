//! M73 (`docs/milestones/M73.md`) — the `Forge` abstraction and the async
//! GitHub provider, tested against a hand-rolled local HTTP mock (no new
//! test dependency, deterministic responses).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M73 A1** — "No `std::process::Command` remains in forge code; calls
//!   honour timeouts (tests with a mock server)."
//! - **M73 A2** — "Repos whose default branch is `master`/`trunk` show CI
//!   correctly."
//! - **M73 A3** — "304 responses cost no rate-limit budget; requests/hour
//!   stay < 20 per active repo."
//!
//! Harness conventions: `tokio::test` runtimes own the client; the mock is
//! a plain TCP listener speaking HTTP/1.1.

use braid_git::ForgePrCreate;
use braid_git::forge::{Forge, ForgeError, ForgeRepoRef, parse_remote};
use braid_git::forge_github::{ForgeConfig, GithubForge};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The responder signature: `(request path, raw headers) -> full response
/// bytes`.
type Responder = Arc<dyn Fn(&str, &str) -> Vec<u8> + Send + Sync>;

/// A tiny deterministic HTTP/1.1 mock: routes are matched by path prefix
/// and answered with the pre-built response bytes.
struct MockForge {
    addr: String,
    hits: Arc<AtomicUsize>,
    handle: tokio::task::JoinHandle<()>,
}

impl MockForge {
    /// Spawns the mock; `answer` receives the request path (and the raw
    /// headers block) and returns the full HTTP response bytes.
    async fn spawn(answer: Responder) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string();
        let hits = Arc::new(AtomicUsize::new(0));
        let hit_counter = Arc::clone(&hits);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let answer = Arc::clone(&answer);
                let hits = Arc::clone(&hit_counter);
                tokio::spawn(async move {
                    let _ = serve_one(stream, answer, hits).await;
                });
            }
        });
        Ok(Self { addr, hits, handle })
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn shutdown(self) {
        self.handle.abort();
    }
}

async fn serve_one(
    stream: TcpStream,
    answer: Responder,
    hits: Arc<AtomicUsize>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut headers = String::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if line == "\r\n" || line.is_empty() {
            break;
        }
        headers.push_str(&line);
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    hits.fetch_add(1, Ordering::Relaxed);
    let body = answer(&path, &headers);
    reader.get_mut().write_all(&body).await?;
    reader.get_mut().flush().await?;
    Ok(())
}

fn ok_response(body: &str, extra_headers: &[&str]) -> Vec<u8> {
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    for header in extra_headers {
        response.push_str(header);
        response.push_str("\r\n");
    }
    response.push_str("\r\n");
    response.push_str(body);
    response.into_bytes()
}

fn error_response(status: &str, extra_headers: &[&str]) -> Vec<u8> {
    let body = "{\"message\":\"nope\"}";
    let mut response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    for header in extra_headers {
        response.push_str(header);
        response.push_str("\r\n");
    }
    response.push_str("\r\n");
    response.push_str(body);
    response.into_bytes()
}

fn repo_body(default_branch: &str) -> String {
    format!(
        "{{\"default_branch\":\"{default_branch}\",\"html_url\":\"https://github.com/o/r\",\"full_name\":\"o/r\"}}"
    )
}

fn client(base: &str) -> GithubForge {
    // The mock-server assertions are not about latency: on a loaded shared
    // host a 200 ms connect can lose the race with the mock's own accept
    // loop, so the budgets stretch with the 1-minute load average.
    if host_load_is_high() {
        client_with_timeouts(base, Duration::from_secs(10), Duration::from_secs(5))
    } else {
        client_with_timeouts(base, Duration::from_millis(500), Duration::from_millis(200))
    }
}

fn client_with_timeouts(
    base: &str,
    request_timeout: Duration,
    connect_timeout: Duration,
) -> GithubForge {
    GithubForge::with_config(
        base,
        &ForgeConfig {
            request_timeout,
            connect_timeout,
            backoff: Duration::from_millis(1),
            ..ForgeConfig::default()
        },
    )
}

/// CREW rule: wall-clock gates are load-tolerant on the shared host
/// (1-minute load average above 8).
fn host_load_is_high() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("sysctl")
            .args(["-n", "vm.loadavg"])
            .output()
            .ok()
            .and_then(|out| {
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.split_whitespace()
                    .find_map(|token| token.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|raw| {
                raw.split_whitespace()
                    .next()
                    .and_then(|value| value.parse::<f64>().ok())
            })
            .is_some_and(|load| load > 8.0)
    }
}

fn err_code(err: &ForgeError) -> &'static str {
    match err {
        ForgeError::Auth => "auth",
        ForgeError::RateLimit { .. } => "rate_limit",
        ForgeError::Network(_) => "network",
        ForgeError::NotFound(_) => "not_found",
        ForgeError::Timeout => "timeout",
        ForgeError::Protocol(_) => "protocol",
        // M79 T1: the capability-degradation answer.
        ForgeError::Unsupported(_) => "unsupported",
    }
}

/// M73 T1: the trait resolves the default branch from the API — never a
/// hard-wired `main` (A2: `master`/`trunk` repos show CI correctly).
#[tokio::test]
async fn default_branch_comes_from_the_api() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| match path {
        p if p.starts_with("/repos/o/r") => ok_response(&repo_body("trunk"), &[]),
        _ => error_response("404 Not Found", &[]),
    }))
    .await?;
    let forge = client(&mock.base());
    let repo = ForgeRepoRef {
        host: mock.addr.clone(),
        owner: "o".into(),
        repo: "r".into(),
    };
    let info = forge.repo_info(&repo).await?;
    assert_eq!(
        info.default_branch, "trunk",
        "the API answer wins: {info:?}"
    );
    let branch = forge.default_branch(&repo).await?;
    assert_eq!(branch, "trunk");
    mock.shutdown();
    Ok(())
}

/// M73 A2: `branch_checks` follows the branch it is given (the old `gh`
/// query was pinned to `main` — `master`/`trunk` repos must roll up too).
#[tokio::test]
async fn branch_checks_follow_the_given_branch() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| {
        if path.starts_with("/repos/o/r/commits/trunk/status") {
            ok_response("{\"state\":\"failure\"}", &[])
        } else {
            error_response("404 Not Found", &[])
        }
    }))
    .await?;
    let forge = client(&mock.base());
    let repo = ForgeRepoRef {
        host: mock.addr.clone(),
        owner: "o".into(),
        repo: "r".into(),
    };
    let checks = forge.branch_checks(&repo, "trunk").await?;
    assert_eq!(checks.state, "failure", "the trunk rollup travels");
    mock.shutdown();
    Ok(())
}

/// M73 A1: a hung server is abandoned at the configured deadline with the
/// typed `Timeout` error (the `gh` path had no timeout at all).
#[tokio::test]
async fn calls_honour_timeouts() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|_path, _headers| {
        // Sleep past the client's 500 ms request timeout before answering.
        std::thread::sleep(Duration::from_millis(900));
        ok_response(&repo_body("main"), &[])
    }))
    .await?;
    let forge = client_with_timeouts(
        &mock.base(),
        Duration::from_millis(500),
        Duration::from_millis(200),
    );
    let repo = ForgeRepoRef {
        host: mock.addr.clone(),
        owner: "o".into(),
        repo: "r".into(),
    };
    let started = std::time::Instant::now();
    let err = forge
        .repo_info(&repo)
        .await
        .err()
        .ok_or_else(|| anyhow::anyhow!("a hung server must time out"))?;
    let ceiling = if host_load_is_high() {
        Duration::from_secs(5)
    } else {
        Duration::from_millis(1500)
    };
    assert!(started.elapsed() < ceiling, "prompt timeout");
    assert_eq!(err_code(&err), "timeout", "typed timeout: {err}");
    mock.shutdown();
    Ok(())
}

/// M73 A3: a 304 costs no request budget and serves the cached body — the
/// second `repo_info` leaves the budget counter untouched.
#[tokio::test]
async fn etag_304_costs_no_budget() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|_path, headers| {
        if headers.contains("if-none-match:") {
            error_response("304 Not Modified", &[])
        } else {
            ok_response(&repo_body("main"), &["ETag: \"v1\""])
        }
    }))
    .await?;
    let forge = client(&mock.base());
    let repo = ForgeRepoRef {
        host: mock.addr.clone(),
        owner: "o".into(),
        repo: "r".into(),
    };
    let first = forge.repo_info(&repo).await?;
    assert_eq!(forge.budget_used(), 1, "the first fetch consumes budget");
    let second = forge.repo_info(&repo).await?;
    assert_eq!(
        first.default_branch, second.default_branch,
        "the cached body serves on 304"
    );
    assert_eq!(
        forge.budget_used(),
        1,
        "A3: the 304 costs no rate-limit budget"
    );
    mock.shutdown();
    Ok(())
}

/// M73 T2: a secondary rate limit surfaces the typed error with the
/// server's `Retry-After` (no infinite retry loop).
#[tokio::test]
async fn rate_limit_surfaces_retry_after() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|_path, _headers| {
        error_response("429 Too Many Requests", &["Retry-After: 30"])
    }))
    .await?;
    let forge = client(&mock.base());
    let repo = ForgeRepoRef {
        host: mock.addr.clone(),
        owner: "o".into(),
        repo: "r".into(),
    };
    let err = forge
        .repo_info(&repo)
        .await
        .err()
        .ok_or_else(|| anyhow::anyhow!("a 429 must fail"))?;
    match err {
        ForgeError::RateLimit {
            retry_after_secs: Some(30),
        } => {}
        other => anyhow::bail!("expected RateLimit(30), got {other:?}"),
    }
    mock.shutdown();
    Ok(())
}

/// M73 A3: the per-hour request budget caps the flood — beyond the cap the
/// client refuses with `RateLimit` before spending another request.
#[tokio::test]
async fn request_budget_is_capped() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|_path, _headers| {
        ok_response(&repo_body("main"), &[])
    }))
    .await?;
    let forge = GithubForge::with_config(
        &mock.base(),
        &ForgeConfig {
            budget_per_hour: 2,
            ..ForgeConfig::default()
        },
    );
    let repo = ForgeRepoRef {
        host: mock.addr.clone(),
        owner: "o".into(),
        repo: "r".into(),
    };
    forge.repo_info(&repo).await?;
    forge.repo_info(&repo).await?;
    let err = forge
        .repo_info(&repo)
        .await
        .err()
        .ok_or_else(|| anyhow::anyhow!("the budget must cap the third call"))?;
    assert_eq!(err_code(&err), "rate_limit");
    assert_eq!(mock.hits.load(Ordering::Relaxed), 2, "no wasted request");
    mock.shutdown();
    Ok(())
}

/// M73 T1: the error taxonomy maps the wire failures onto the typed
/// variants (`ForgeError`).
#[tokio::test]
async fn errors_map_to_typed_variants() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| {
        if path.contains("/missing") {
            error_response("404 Not Found", &[])
        } else {
            error_response("401 Unauthorized", &[])
        }
    }))
    .await?;
    let forge = client(&mock.base());
    let repo = ForgeRepoRef {
        host: mock.addr.clone(),
        owner: "o".into(),
        repo: "r".into(),
    };
    let err = forge
        .repo_info(&repo)
        .await
        .err()
        .ok_or_else(|| anyhow::anyhow!("401 must fail"))?;
    assert_eq!(err_code(&err), "auth");

    let missing = ForgeRepoRef {
        host: mock.addr.clone(),
        owner: "o".into(),
        repo: "missing".into(),
    };
    let err = forge
        .repo_info(&missing)
        .await
        .err()
        .ok_or_else(|| anyhow::anyhow!("404 must fail"))?;
    assert_eq!(err_code(&err), "not_found");
    mock.shutdown();
    Ok(())
}

/// M73 T1: `pull_requests` maps REST PRs onto the dashboard receipt shape
/// (merged only, capped at three like the old rollup).
#[tokio::test]
async fn pull_requests_map_to_model_receipts() -> anyhow::Result<()> {
    let mock = MockForge::spawn(Arc::new(|path, _headers| {
        if path.starts_with("/repos/o/r/pulls") {
            let body = "[{\"number\":7,\"title\":\"feat: one\",\"html_url\":\"https://host/7\",\"merged_at\":\"2026-12-01T00:00:00Z\"},{\"number\":8,\"title\":\"wip\",\"html_url\":\"https://host/8\",\"merged_at\":null}]";
            ok_response(body, &[])
        } else {
            error_response("404 Not Found", &[])
        }
    }))
    .await?;
    let forge = client(&mock.base());
    let repo = ForgeRepoRef {
        host: mock.addr.clone(),
        owner: "o".into(),
        repo: "r".into(),
    };
    let prs = forge.pull_requests(&repo, "main").await?;
    assert_eq!(prs.len(), 1, "unmerged PRs are filtered: {prs:?}");
    assert_eq!(prs[0].number, 7);
    mock.shutdown();
    Ok(())
}

/// M73 A1: no `std::process::Command` remains in the forge modules — the
/// lint reads the forge sources at test time (the A3 lint pattern).
#[test]
fn forge_code_spawns_no_processes() -> anyhow::Result<()> {
    let manifest = env!("CARGO_MANIFEST_DIR");
    for entry in std::fs::read_dir(format!("{manifest}/src"))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("forge") || !name.to_lowercase().ends_with(".rs") {
            continue;
        }
        let source = std::fs::read_to_string(entry.path())?;
        anyhow::ensure!(
            !source.contains("process::Command") && !source.contains("Command::new"),
            "A1 violated: {name} shells out (no std::process::Command may remain in forge code)"
        );
    }
    Ok(())
}

/// M73 T3: remote parsing through `gix` covers https, ssh, scp-like and
/// GHES hosts; the web fixpoint and the `.git` strip keep the M25 corpus
/// behaviour.
#[test]
fn remote_parsing_covers_all_host_forms() -> anyhow::Result<()> {
    let cases = [
        ("https://github.com/o/r.git", "github.com", "o", "r"),
        ("https://github.com/o/r", "github.com", "o", "r"),
        ("git@github.com:o/r.git", "github.com", "o", "r"),
        ("ssh://git@github.com/o/r", "github.com", "o", "r"),
        ("https://ghe.acme.dev/o/r.git", "ghe.acme.dev", "o", "r"),
        ("git@ghe.acme.dev:o/r", "ghe.acme.dev", "o", "r"),
    ];
    for (raw, host, owner, repo) in cases {
        let Some(parsed) = parse_remote(raw) else {
            anyhow::bail!("parse_remote must accept {raw}");
        };
        assert_eq!(parsed.host, host, "host of {raw}");
        assert_eq!(parsed.owner, owner, "owner of {raw}");
        assert_eq!(parsed.repo, repo, "repo of {raw}");
    }
    assert!(
        parse_remote("/definitely/not/a/remote").is_none(),
        "local paths are not forge remotes"
    );
    Ok(())
}

/// M73 T2: a secondary rate limit (403) backs off once (configured backoff)
/// and retries successfully — no infinite loop.
#[tokio::test]
async fn secondary_rate_limit_backs_off_once() -> anyhow::Result<()> {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    let mock = MockForge::spawn(Arc::new(move |_path, _headers| {
        if counter.fetch_add(1, Ordering::Relaxed) == 0 {
            error_response("403 Forbidden", &[])
        } else {
            ok_response(&repo_body("master"), &[])
        }
    }))
    .await?;
    let forge = client(&mock.base());
    let repo = ForgeRepoRef {
        host: mock.addr.clone(),
        owner: "o".into(),
        repo: "r".into(),
    };
    let info = forge.repo_info(&repo).await?;
    assert_eq!(info.default_branch, "master", "the retry succeeds");
    assert_eq!(hits.load(Ordering::Relaxed), 2, "exactly one retry");
    mock.shutdown();
    Ok(())
}

/// M73 T4: `gh auth token` as an optional credential source — the gh CLI
/// config file (`hosts.yml`) is read as data (never executed, never
/// spawned), and the env wins when present.
#[test]
fn gh_hosts_config_supplies_the_token() {
    assert_eq!(
        braid_git::forge::parse_gh_hosts_token(
            "github.com:\n    git_protocol: https\n    oauth_token: ghp_demo\n    user: o\n"
        )
        .as_deref(),
        Some("ghp_demo"),
        "the oauth_token line is the credential source"
    );
    assert_eq!(
        braid_git::forge::parse_gh_hosts_token("github.com:\n    user: o\n"),
        None
    );
}

/// M73 A2 at the refresher level: the H-031 cache receives the DEFAULT
/// branch's CI (a `trunk` repo shows its rollup, not a hard-wired `main`).
#[tokio::test]
async fn refresher_uses_the_default_branch() -> anyhow::Result<()> {
    use braid_git::forge::{ChecksSummary, ForgeIssue, ForgeRepoInfo, ForgeWorkflowRun};

    struct FakeForge;
    #[async_trait::async_trait]
    impl Forge for FakeForge {
        fn capabilities(&self) -> braid_git::forge_capabilities::ForgeCapabilities {
            braid_git::forge_capabilities::ForgeCapabilities::all()
        }

        async fn repo_info(&self, _repo: &ForgeRepoRef) -> Result<ForgeRepoInfo, ForgeError> {
            Ok(ForgeRepoInfo {
                default_branch: "trunk".into(),
                html_url: "https://github.com/o/r".into(),
            })
        }
        async fn branch_checks(
            &self,
            _repo: &ForgeRepoRef,
            branch: &str,
        ) -> Result<ChecksSummary, ForgeError> {
            assert_eq!(
                branch, "trunk",
                "the default branch is queried, never `main`"
            );
            Ok(ChecksSummary {
                state: "success".into(),
            })
        }
        async fn pull_requests(
            &self,
            _repo: &ForgeRepoRef,
            branch: &str,
        ) -> Result<Vec<braid_model::MergedPr>, ForgeError> {
            assert_eq!(branch, "trunk");
            Ok(vec![braid_model::MergedPr {
                number: 1,
                title: "feat: merged".into(),
                url: "https://github.com/o/r/1".into(),
                merged_at_ms: 0,
                author: String::new(),
                base_branch: String::new(),
                is_new: false,
            }])
        }
        async fn workflow_runs(
            &self,
            _repo: &ForgeRepoRef,
            _branch: &str,
        ) -> Result<Vec<ForgeWorkflowRun>, ForgeError> {
            Ok(Vec::new())
        }
        async fn issues(&self, _repo: &ForgeRepoRef) -> Result<Vec<ForgeIssue>, ForgeError> {
            Ok(Vec::new())
        }
    }

    /// The fixture forge does not implement PR create — the default body
    /// answers `Unsupported` (M79 T3 capability honesty).
    impl ForgePrCreate for FakeForge {}

    let dir = tempfile::tempdir()?;
    let repo = dir.path().join("r");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("seed.txt"), "seed\n")?;
    let steps: [&[&str]; 6] = [
        &["init", "-b", "main"],
        &["config", "user.email", "ci@contextbraid.dev"],
        &["config", "user.name", "CI"],
        &["add", "."],
        &["commit", "-m", "feat: seed"],
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    ];
    for args in steps {
        let out = tokio::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .await?;
        anyhow::ensure!(out.status.success(), "git {args:?} failed");
    }

    let refresher = braid_git::forge_worker::ForgeRefresher::new(Arc::new(FakeForge));
    let receipt = refresher.refresh(&repo).await?;
    assert_eq!(receipt.2, "success", "the trunk CI rollup travels");

    let cached = braid_git::forge_worker::cached_pr_receipts(&repo.to_string_lossy());
    let Some((sha, prs, ci)) = cached else {
        anyhow::bail!("the H-031 cache must carry the fresh receipt");
    };
    assert!(!sha.is_empty(), "HEAD sha cached");
    assert_eq!(prs.len(), 1, "the merged receipt cached");
    assert_eq!(ci, "success", "the default-branch CI cached");
    Ok(())
}
