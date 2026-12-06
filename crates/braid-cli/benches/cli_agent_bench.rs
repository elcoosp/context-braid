//! M56 T3 — CLI-agent mapping benches (`docs/milestones/M56.md`): the
//! per-payload cost of the Codex `notify` mapper and the opencode event
//! mapper. Hook/notify paths run once per agent event on the user's
//! machine; their cost must stay trivial (INV-16: budgets are code).

use braid_cli::cli_agents::{map_codex_notify, map_opencode_event};
use criterion::{Criterion, criterion_group, criterion_main};

/// The recorded turn-complete payload (the heaviest mapping path: parse +
/// session resolution + the redacted title).
const CODEX: &str = r#"{"type":"agent-turn-complete","thread-id":"th_9f2c1a44","turn-id":"turn_0187","cwd":"/Users/me/Repos/demo","input-messages":["Rename `foo` to `bar`"],"last-assistant-message":"Renamed foo to bar across three callsites and ran the full test suite twice for confidence."}"#;

/// The recorded opencode idle event (parse + session resolution).
const OPENCODE: &str = r#"{"type":"session.idle","properties":{"info":{"id":"ses_a1b2c3d4e5f6","title":"refactor auth","directory":"/Users/me/Repos/demo"}}}"#;

fn bench_cli_agent_mapping(group: &mut Criterion) {
    let mut group = group.benchmark_group("cli_agents");
    group.throughput(criterion::Throughput::Elements(1));

    group.bench_function("map_codex_notify/turn_complete", |b| {
        b.iter(|| {
            let _ = map_codex_notify(CODEX);
        });
    });

    group.bench_function("map_codex_notify/malformed", |b| {
        b.iter(|| {
            let _ = map_codex_notify("{not json");
        });
    });

    group.bench_function("map_opencode_event/idle", |b| {
        b.iter(|| {
            let _ = map_opencode_event(OPENCODE);
        });
    });

    group.finish();
}

criterion_group!(benches, bench_cli_agent_mapping);
criterion_main!(benches);
