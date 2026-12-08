//! M76 (`docs/milestones/M76.md`) — pull-request awareness, tested against
//! the hand-rolled local HTTP mock (the `forge_github.rs` convention).
//!
//! Roadmap acceptance criteria pinned here (quoted for plan-fidelity):
//! - **M76 A1** — "Fixture-based tests cover draft/open/merged/closed and
//!   review states."
//! - **M76 T1** — "Query PR by head branch; expose title, number, draft
//!   state, review decision, requested reviewers, unresolved threads count,
//!   mergeable state, labels."
//! - **M76 T2** — "Add actions: open PR, copy URL, mark ready, request
//!   review (confirmation), enable auto-merge where permitted."
//! - **M76 T4** — "Cache with `ETags`; honour rate limits."
//!
//! The harness conventions follow `tests/forge_github.rs`: a tiny
//! deterministic HTTP/1.1 mock, `tokio::test` runtimes owning the client.

use braid_git::forge::{
    Forge, ForgeError, ForgePrActions, ForgeRepoRef, PrEventKind, PrMergeState, PrReviewDecision,
    PrState, pr_events,
};
use braid_git::forge_github::{ForgeConfig, GithubForge};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The responder signature: `(request path, raw headers, body) -> full
/// response bytes`.
type Responder = Arc<dyn Fn(&str, &str, &str) -> Vec<u8> + Send + Sync>;

/// A tiny deterministic HTTP/1.1 mock (`forge_github.rs` convention).
struct MockForge {
    addr: String,
    handle: tokio::task::JoinHandle<()>,
}

impl MockForge {
    async fn spawn(answer: Responder) -> anyhow::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?.to_string();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let answer = Arc::clone(&answer);
                tokio::spawn(async move {
                    let _ = serve_one(stream, answer).await;
                });
            }
        });
        Ok(Self { addr, handle })
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    fn shutdown(self) {
        self.handle.abort();
    }
}

async fn serve_one(mut stream: TcpStream, answer: Responder) -> std::io::Result<()> {
    let (reader_half, mut writer_half) = stream.split();
    let mut reader = BufReader::new(reader_half);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut headers = String::new();
    let mut body = String::new();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if let Some(value) = trimmed.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = value.trim().parse().unwrap_or(0);
        }
        headers.push_str(&line);
    }
    if content_length > 0 {
        let mut buffer = vec![0u8; content_length];
        tokio::io::AsyncReadExt::read_exact(&mut reader, &mut buffer).await?;
        body.push_str(&String::from_utf8_lossy(&buffer));
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    let response = answer(&path, &headers, &body);
    writer_half.write_all(&response).await?;
    writer_half.flush().await?;
    Ok(())
}

fn response(status: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

/// One PR list row in the exact shape `GET /pulls?head=…&state=all` returns.
fn pr_row(number: u64, state: &str, draft: bool, merged_at: Option<&str>) -> String {
    json!({
        "number": number,
        "title": format!("PR #{number}"),
        "state": state,
        "draft": draft,
        "html_url": format!("https://github.com/acme/widgets/pull/{number}"),
        "merged_at": merged_at,
        "mergeable": null,
        "mergeable_state": "unknown",
        "labels": [{"name": "agent"}, {"name": "needs-review"}],
        "requested_reviewers": [{"login": "octo"}],
        "head": {"ref": "feature/x"},
    })
    .to_string()
}

fn config() -> ForgeConfig {
    ForgeConfig {
        connect_timeout: Duration::from_secs(2),
        request_timeout: Duration::from_secs(3),
        budget_per_hour: 100,
        max_concurrency: 2,
        backoff: Duration::from_millis(10),
        // M77 T2 added the receipts knob to `ForgeConfig` after this
        // fixture was written; the M76 default (10) is what the PR
        // fixtures assume.
        receipts_limit: 10,
    }
}

/// The fixture repository (fresh per call — `ForgeRepoRef` owns `String`s).
fn repo() -> ForgeRepoRef {
    ForgeRepoRef {
        host: "github.com".into(),
        owner: "acme".into(),
        repo: "widgets".into(),
    }
}

/// **M76 A1** (the plan-pinning test): the fixture set covers the four PR
/// lifecycles — draft, open, merged, closed — each served verbatim by the
/// mock and mapped onto the typed model.
#[tokio::test]
async fn m76_a1_fixtures_cover_draft_open_merged_closed() {
    for (index, (state, draft, merged_at, expected)) in [
        ("open", true, None, PrState::Draft),
        ("open", false, None, PrState::Open),
        (
            "closed",
            false,
            Some("2026-12-07T09:00:00Z"),
            PrState::Merged,
        ),
        ("closed", false, None, PrState::Closed),
    ]
    .into_iter()
    .enumerate()
    {
        let number = 100 + index as u64;
        let mock = MockForge::spawn(Arc::new(move |path, _headers, _body| {
            if path.contains("/pulls?") {
                response(
                    "200 OK",
                    &format!("[{}]", pr_row(number, state, draft, merged_at)),
                )
            } else if path.contains("/reviews") {
                response("200 OK", "[]")
            } else {
                response("404 Not Found", "{}")
            }
        }))
        .await
        .expect("mock");
        let forge = GithubForge::with_config(&mock.base(), &config());
        let pr = forge
            .pull_request_for_branch(&repo(), "feature/x")
            .await
            .expect("the forge answers");
        let pr = pr.expect("the branch carries a PR");
        assert_eq!(pr.state, expected, "fixture {index}");
        assert_eq!(pr.number, number);
        assert_eq!(pr.head_branch, "feature/x");
        mock.shutdown();
    }
}

/// **M76 T1**: the exposed fields ride the payload — title, number, draft
/// state, review decision, requested reviewers, unresolved threads count,
/// mergeable state and labels.
#[tokio::test]
async fn m76_t1_fields_are_exposed() {
    let mock = MockForge::spawn(Arc::new(|path, _headers, _body| {
        if path.contains("/pulls?") {
            response("200 OK", &format!("[{}]", pr_row(42, "open", false, None)))
        } else if path.contains("/reviews") {
            response(
                "200 OK",
                r#"[{"id": 9, "user": {"login": "ada"}, "state": "APPROVED"}]"#,
            )
        } else if path.contains("graphql") || path.contains("/graphql") {
            response(
                "200 OK",
                r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[{"isResolved":false},{"isResolved":false},{"isResolved":true}]}}}}}"#,
            )
        } else {
            response("404 Not Found", "{}")
        }
    }))
    .await
    .expect("mock");
    let forge = GithubForge::with_config(&mock.base(), &config());
    let pr = forge
        .pull_request_for_branch(&repo(), "feature/x")
        .await
        .expect("answer")
        .expect("a PR for the branch");
    assert_eq!(pr.number, 42);
    assert_eq!(pr.title, "PR #42");
    assert_eq!(pr.html_url, "https://github.com/acme/widgets/pull/42");
    assert_eq!(pr.state, PrState::Open, "the row is not a draft");
    assert_eq!(pr.review_decision, Some(PrReviewDecision::Approved));
    assert_eq!(pr.requested_reviewers, ["octo"]);
    assert_eq!(
        pr.unresolved_comment_threads,
        Some(2),
        "only unresolved threads count (the resolved one is not)"
    );
    assert_eq!(pr.labels, ["agent", "needs-review"]);
    assert_eq!(pr.merge_state, PrMergeState::Unknown, "unknown is honest");
    mock.shutdown();
}

/// **M76 A1**: the review-state fixtures — the last review per user decides
/// (GitHub's documented semantics): approval wins over older
/// changes-requested, a newer changes-requested flips the decision, and a
/// dismissed review removes its author's vote.
#[tokio::test]
async fn m76_a1_review_states_follow_last_review_per_user() {
    for (reviews, expected) in [
        // Latest per user: ada approved last → approved.
        (
            r#"[{"id": 1, "user": {"login": "ada"}, "state": "CHANGES_REQUESTED"},
                {"id": 2, "user": {"login": "ada"}, "state": "APPROVED"}]"#,
            Some(PrReviewDecision::Approved),
        ),
        // Newer changes-requested flips it.
        (
            r#"[{"id": 1, "user": {"login": "ada"}, "state": "APPROVED"},
                {"id": 2, "user": {"login": "grace"}, "state": "CHANGES_REQUESTED"}]"#,
            Some(PrReviewDecision::ChangesRequested),
        ),
        // A dismissed approval is no vote — GitHub reports review_required
        // (the decision exists but stands against nobody).
        (
            r#"[{"id": 1, "user": {"login": "ada"}, "state": "APPROVED"},
                {"id": 2, "user": {"login": "ada"}, "state": "DISMISSED"}]"#,
            Some(PrReviewDecision::ReviewRequired),
        ),
        // Comment-only reviews decide nothing beyond review_required.
        (
            r#"[{"id": 1, "user": {"login": "ada"}, "state": "COMMENTED"}]"#,
            Some(PrReviewDecision::ReviewRequired),
        ),
    ] {
        let mock = MockForge::spawn(Arc::new(move |path, _headers, _body| {
            if path.contains("/pulls?") {
                response("200 OK", &format!("[{}]", pr_row(7, "open", false, None)))
            } else if path.contains("/reviews") {
                response("200 OK", reviews)
            } else {
                response("404 Not Found", "{}")
            }
        }))
        .await
        .expect("mock");
        let forge = GithubForge::with_config(&mock.base(), &config());
        let pr = forge
            .pull_request_for_branch(&repo(), "feature/x")
            .await
            .expect("answer")
            .expect("a PR");
        assert_eq!(pr.review_decision, expected, "reviews: {reviews}");
        mock.shutdown();
    }
}

/// A branch without a PR answers `Ok(None)` — honest absence, never a
/// fabricated PR.
#[tokio::test]
async fn m76_branch_without_pr_answers_none() {
    let mock = MockForge::spawn(Arc::new(|_path, _headers, _body| response("200 OK", "[]")))
        .await
        .expect("mock");
    let forge = GithubForge::with_config(&mock.base(), &config());
    let pr = forge
        .pull_request_for_branch(&repo(), "no-pr-here")
        .await
        .expect("the query succeeds");
    assert!(pr.is_none());
    mock.shutdown();
}

/// **M76 T4**: the PR-list GET is conditional — the second fetch with an
/// unchanged body is a 304 that serves the cached answer without consuming
/// budget (the sub-resource calls re-fetch with their own `ETags`; the
/// list itself is free).
#[tokio::test]
async fn m76_t4_etag_cache_serves_304_without_budget() {
    let conditionals = Arc::new(std::sync::Mutex::new(Vec::<bool>::new()));
    let log = Arc::clone(&conditionals);
    let etag = "\"W/\"pr-etag\"\"";
    let mock = MockForge::spawn(Arc::new(move |path, headers, _body| {
        if path.contains("/pulls?") {
            let conditional = headers.to_ascii_lowercase().contains("if-none-match");
            log.lock().expect("conditional log").push(conditional);
            if conditional {
                // A 304 carries no body; the provider serves the cache.
                response("304 Not Modified", "")
            } else {
                let body = format!("[{}]", pr_row(42, "open", false, None));
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\netag: {etag}\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes()
            }
        } else if path.contains("/reviews") {
            response("200 OK", "[]")
        } else {
            response("404 Not Found", "{}")
        }
    }))
    .await
    .expect("mock");
    let forge = GithubForge::with_config(&mock.base(), &config());
    let first = forge
        .pull_request_for_branch(&repo(), "feature/x")
        .await
        .expect("first fetch")
        .expect("a PR");
    assert_eq!(first.number, 42);
    let used_after_first = forge.budget_used();
    let second = forge
        .pull_request_for_branch(&repo(), "feature/x")
        .await
        .expect("second fetch")
        .expect("a PR");
    assert_eq!(second.number, 42);
    let list_calls = conditionals.lock().expect("conditional log").clone();
    assert_eq!(
        list_calls,
        [false, true],
        "the second list GET went conditional (If-None-Match)"
    );
    // The 304 itself consumed nothing: the budget grew only by the
    // sub-resource calls (reviews + GraphQL threads).
    assert_eq!(
        forge.budget_used() - used_after_first,
        2,
        "the 304 costs no budget (M73 A3, reused by M76 T4)"
    );
    mock.shutdown();
}

/// **M76 T2**: the action verbs land on the right endpoints with the right
/// bodies; failures map onto the typed error taxonomy.
#[tokio::test]
async fn m76_t2_actions_hit_the_documented_endpoints() {
    let calls = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let log = Arc::clone(&calls);
    let mock = MockForge::spawn(Arc::new(move |path, _headers, body| {
        if let Some(rest) = path.strip_prefix("/repos/acme/widgets/pulls/42") {
            log.lock()
                .expect("call log")
                .push((rest.to_string(), body.to_string()));
        }
        match path {
            "/repos/acme/widgets/pulls/42" if body.contains("draft") => {
                response("200 OK", pr_row(42, "open", false, None).as_str())
            }
            "/repos/acme/widgets/pulls/42/requested_reviewers" => response("201 Created", "{}"),
            "/repos/acme/widgets/pulls/42/auto-merge" => response("202 Accepted", "{}"),
            "/repos/acme/widgets/pulls/43/auto-merge" => response("409 Conflict", "{}"),
            _ => response("404 Not Found", "{}"),
        }
    }))
    .await
    .expect("mock");
    let forge = GithubForge::with_config(&mock.base(), &config());
    forge
        .mark_pr_ready(&repo(), 42)
        .await
        .expect("mark ready succeeds");
    forge
        .request_pr_review(&repo(), 42, "ada")
        .await
        .expect("request review succeeds");
    forge
        .enable_pr_auto_merge(&repo(), 42, "squash")
        .await
        .expect("auto-merge succeeds");
    let error = forge
        .enable_pr_auto_merge(&repo(), 43, "squash")
        .await
        .expect_err("a conflicting auto-merge surfaces");
    assert!(
        matches!(error, ForgeError::Network(_)),
        "409 maps: {error:?}"
    );

    let calls = calls.lock().expect("call log").clone();
    assert!(
        calls
            .iter()
            .any(|(path, body)| path.is_empty() && body.contains("draft")),
        "mark ready PATCHes the PR: {calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|(path, body)| path == "/requested_reviewers" && body.contains("ada")),
        "request review posts the reviewer: {calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|(path, body)| path == "/auto-merge" && body.contains("squash")),
        "auto-merge carries the merge method: {calls:?}"
    );
    mock.shutdown();
}

/// **M76 T3**: the event derivation is pure and id-based — first sight is
/// the baseline, merges and decision transitions fire exactly one event,
/// and newly requested reviewers each get their own event.
#[test]
fn m76_t3_events_derive_from_snapshot_transitions() {
    let pr = |decision: Option<PrReviewDecision>, reviewers: &[&str]| ForgePullRequest {
        number: 12,
        title: "Add PR awareness".into(),
        html_url: "https://github.com/acme/widgets/pull/12".into(),
        state: PrState::Open,
        review_decision: decision,
        requested_reviewers: reviewers.iter().map(|name| (*name).into()).collect(),
        unresolved_comment_threads: Some(1),
        merge_state: PrMergeState::Mergeable,
        labels: vec![],
        head_branch: "feature/x".into(),
    };

    // First sight: the baseline, never a notification storm.
    let current = pr(None, &[]);
    assert_eq!(pr_events(None, &current).len(), 0);

    // A new review request fires per login, with a stable event id.
    let with_reviewer = pr(None, &["octo"]);
    let events = pr_events(Some(&current), &with_reviewer);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, PrEventKind::ReviewRequested);
    assert_eq!(events[0].id, "pr:12:review-requested:octo");

    // The decision transition fires once, id stable per kind.
    let approved = pr(Some(PrReviewDecision::Approved), &["octo"]);
    let events = pr_events(Some(&with_reviewer), &approved);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, PrEventKind::Approved);
    assert_eq!(events[0].id, "pr:12:approved");

    // Re-running the derivation on an unchanged snapshot is empty — the
    // dedupe contract rests on stable ids (INV-14).
    assert_eq!(pr_events(Some(&approved), &approved).len(), 0);

    // Merge fires exactly once (the merged state is terminal).
    let mut merged = approved.clone();
    merged.state = PrState::Merged;
    let events = pr_events(Some(&approved), &merged);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, PrEventKind::Merged);
    assert_eq!(events[0].id, "pr:12:merged");
    assert_eq!(pr_events(Some(&merged), &merged).len(), 0);

    // Changes-requested after approval flips with its own id.
    let mut blocked = approved.clone();
    blocked.review_decision = Some(PrReviewDecision::ChangesRequested);
    let events = pr_events(Some(&approved), &blocked);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, PrEventKind::ChangesRequested);
    assert_eq!(events[0].id, "pr:12:changes-requested");
}

// The model import the events test needs (kept last so the fixture helpers
// above read first).
use braid_git::forge::ForgePullRequest;
