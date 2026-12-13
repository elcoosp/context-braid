//! Criterion bench for the M198 local API (`docs/milestones/M198.md`):
//! the route-dispatch hot path (GET /v1/workspaces over a
//! 200-workspace backend, the auth+scope gate) and the `OpenAPI`
//! document render, so the stable REST surface stays inside the M27
//! budget. Runs with
//! `cargo bench -p braid-cli --bench local_api_criterion`.

use braid_cli::local_api::{LocalApiConfig, LocalApiServer, SCOPE_READ, openapi_document};
use braid_cli::mcp_server::{
    ArtifactSummary, McpBackend, McpToolError, SessionStatusSummary, WorkspaceSummary,
};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

/// A backend with 200 workspaces — the §4 target scale with headroom.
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
                created_at_ms: 1_760_000_000_000,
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

fn bench_workspaces_dispatch(c: &mut Criterion) {
    let server = LocalApiServer::new(
        LargeBackend,
        LocalApiConfig {
            scopes: vec![SCOPE_READ.to_string()],
            ..LocalApiConfig::default()
        },
    );
    c.bench_function("local_api/workspaces_200_repos", |b| {
        b.iter(|| {
            let response = server.handle_request("GET", "/v1/workspaces", "", &[], "");
            black_box(response.status);
        });
    });
}

fn bench_openapi_render(c: &mut Criterion) {
    c.bench_function("local_api/openapi_render", |b| {
        b.iter(|| {
            let doc = openapi_document();
            black_box(doc.to_string().len());
        });
    });
}

criterion_group!(benches, bench_workspaces_dispatch, bench_openapi_render);
criterion_main!(benches);
