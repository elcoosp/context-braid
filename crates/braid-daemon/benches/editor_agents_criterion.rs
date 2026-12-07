//! M58 (`docs/milestones/M58.md`): the editor-agent ingest costs — the ASP
//! report path with the M58 fields (branch/focused validation, sticky
//! hints, tab synthesis) and the T3 Accessibility-title heuristics the
//! dashboard assembly runs per repository per build. A bench never panics
//! (workspace lints deny `expect`/`panic!`).

use braid_daemon::asp::AspRegistry;
use braid_daemon::editor_agents::editor_fallback;
use braid_platform::EditorWindowDetails;
use braid_proto::v2::{AspReportParams, AspState};
use criterion::{Criterion, criterion_group, criterion_main};
use std::path::Path;

/// One companion report for a VS Code workspace (the M58 T2 shape).
fn companion_report(session: usize, branch: Option<&str>) -> AspReportParams {
    AspReportParams {
        state: AspState::Working,
        agent: "vscode".to_string(),
        session_id: format!("ws-{session}"),
        repo: Some("/repos/repo-{session}".to_string()),
        cwd: None,
        title: Some("Cursor Agent — repo".to_string()),
        progress: None,
        url: None,
        branch: branch.map(str::to_string),
        focused: Some(true),
    }
}

fn bench_companion_ingest(c: &mut Criterion) {
    c.bench_function("m58_companion_report_ingest", |b| {
        b.iter(|| {
            let mut registry = AspRegistry::new();
            for session in 0..64 {
                let params = companion_report(session, Some("feature/companion"));
                // Bounds, sticky hints, tab synthesis — the accepted path.
                let _ = registry.apply_report(
                    &params,
                    Some(Path::new("/repos/repo")),
                    None,
                    Some(7),
                    1_000 + u64::try_from(session).unwrap_or(0),
                );
            }
        });
    });
    // The sticky-hint heartbeat: a report that omits branch/focused keeps
    // the session's last known values (the intermittent-reporter path).
    c.bench_function("m58_companion_heartbeat_sticky", |b| {
        b.iter(|| {
            let mut registry = AspRegistry::new();
            let first = companion_report(1, Some("main"));
            let _ = registry.apply_report(&first, Some(Path::new("/repos/repo")), None, Some(7), 1);
            let mut heartbeat = companion_report(1, None);
            heartbeat.branch = None;
            heartbeat.focused = None;
            let _ = registry.apply_report(&heartbeat, None, None, Some(7), 2);
        });
    });
}

fn bench_title_heuristics(c: &mut Criterion) {
    // 64 watched repositories, one editor window each: the dashboard
    // assembly's per-build fallback work (M58 T3).
    let details: Vec<EditorWindowDetails> = (0..64)
        .map(|index| EditorWindowDetails {
            repo_path: std::path::PathBuf::from(format!("/repos/repo-{index}")),
            title: if index % 2 == 0 {
                "⏺ Cursor Agent — repo".to_string()
            } else {
                "main.rs — repo — Cursor".to_string()
            },
        })
        .collect();
    c.bench_function("m58_editor_title_fallback", |b| {
        b.iter(|| {
            details
                .iter()
                .map(|detail| {
                    editor_fallback(&details, &detail.repo_path).status
                        == braid_model::domain::AgentStatus::Working
                })
                .filter(|working| *working)
                .count()
        });
    });
}

criterion_group!(benches, bench_companion_ingest, bench_title_heuristics,);
criterion_main!(benches);
