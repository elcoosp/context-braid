//! Criterion bench for the M196 MCP server (`docs/milestones/M196.md`):
//! the message-handling hot paths a standard client drives — the
//! `tools/list` catalogue render and the `tools/call` dispatch over a
//! backend carrying a 200-workspace dashboard (the §4 target scale with
//! headroom). Runs with
//! `cargo bench -p braid-cli --bench mcp_criterion`.

use braid_cli::mcp_server::{
    ArtifactSummary, ClientSession, McpBackend, McpServer, McpServerConfig, McpToolError,
    SessionStatusSummary, WorkspaceSummary,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

/// A backend with 200 workspaces and 1 000 sessions — the §4 target
/// scale ("50 repos, 20 tabs") with headroom, so the catalogue and the
/// dispatch stay honest at budget scale.
struct LargeBackend;

impl McpBackend for LargeBackend {
    fn list_workspaces(&self) -> Result<Vec<WorkspaceSummary>, McpToolError> {
        Ok((0..200)
            .map(|index| WorkspaceSummary {
                repo_name: format!("repo-{index:03}"),
                repo_path: format!("/code/repo-{index:03}"),
                git_branch: "main".to_string(),
                dirty_files: index % 7,
                sessions: 5,
            })
            .collect())
    }

    fn get_session_status(&self, session_ref: &str) -> Result<SessionStatusSummary, McpToolError> {
        Ok(SessionStatusSummary {
            repo_name: session_ref.to_string(),
            tab_ref: "chromium:1:10".to_string(),
            title: "synthetic session".to_string(),
            url: "https://chat.example.com/c/1".to_string(),
            status: "working".to_string(),
            updated_at_ms: 1_760_000_000_000,
            is_focused: false,
        })
    }

    fn build_context_pack(&self, repo_name: &str) -> Result<String, McpToolError> {
        Ok(format!("# Context pack: {repo_name}\n"))
    }

    fn list_artifacts(&self, limit: usize) -> Result<Vec<ArtifactSummary>, McpToolError> {
        Ok((0..limit.min(50))
            .map(|index| ArtifactSummary {
                id: format!("sha256-{index:032x}"),
                kind: "archive".to_string(),
                source: "chat.example.com".to_string(),
                size_bytes: 2048,
                created_at_ms: 1_760_000_000_000 + u64::try_from(index).unwrap_or(0),
            })
            .collect())
    }

    fn focus_workspace(&self, _repo_name: &str) -> Result<(), McpToolError> {
        Ok(())
    }

    fn read_resource(&self, _uri: &str) -> Result<String, McpToolError> {
        Ok("[]".to_string())
    }
}

/// A handshake + call transcript pair, reused per iteration.
fn transcript() -> (String, String) {
    (
        r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"bench-client","version":"1.0"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_workspaces","arguments":{}}}"#.to_string(),
    )
}

fn bench_tools_list(c: &mut Criterion) {
    let server = McpServer::new(LargeBackend, McpServerConfig::default());
    c.bench_function("mcp/tools_list_catalogue", |b| {
        b.iter(|| {
            let mut session = ClientSession::new();
            server.handle_message(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
                &mut session,
            );
            black_box(());
        });
    });
}

fn bench_tools_call_dispatch(c: &mut Criterion) {
    let server = McpServer::new(LargeBackend, McpServerConfig::default());
    let (initialize, call) = transcript();
    c.bench_function("mcp/tools_call_200_workspaces", |b| {
        b.iter(|| {
            let mut session = ClientSession::new();
            server.handle_message(black_box(&initialize), &mut session);
            let reply = server.handle_message(black_box(&call), &mut session);
            black_box(reply.as_deref().map_or(0, str::len));
        });
    });
}

fn bench_rate_limit_check(c: &mut Criterion) {
    let server = McpServer::new(
        LargeBackend,
        McpServerConfig {
            rate_limit_per_minute: Some(1_000),
            ..McpServerConfig::default()
        },
    );
    let (initialize, call) = transcript();
    c.bench_function("mcp/rate_limited_dispatch", |b| {
        b.iter(|| {
            let mut session = ClientSession::new();
            server.handle_message(black_box(&initialize), &mut session);
            for _ in 0..10 {
                server.handle_message(black_box(&call), &mut session);
            }
            black_box(());
        });
    });
}

criterion_group!(
    benches,
    bench_tools_list,
    bench_tools_call_dispatch,
    bench_rate_limit_check,
);
criterion_main!(benches);
