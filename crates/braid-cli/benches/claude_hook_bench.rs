//! M55 T4 — hook-mapping benches (`docs/milestones/M55.md`): the per-payload
//! cost of `map_hook_payload` (JSON parse + state mapping + the T3
//! redaction) and `redact_preview` itself. The hook path runs once per
//! Claude Code event on the user's machine; its cost must stay trivial so
//! hooks never add perceptible latency to the agent.

use braid_cli::claude_hooks::{map_hook_payload, redact_preview};
use criterion::{Criterion, criterion_group, criterion_main};

/// The recorded notification payload (the heaviest mapping path: parse +
/// attention template + redaction).
const NOTIFICATION: &str = r#"{"session_id":"a1b2c3d4-e5f6-7890-abcd-ef1234567890","transcript_path":"/Users/me/.claude/projects/x.jsonl","cwd":"/Users/me/Repos/demo","hook_event_name":"Notification","message":"Claude needs your permission to use Bash"}"#;

fn bench_hook_mapping(group: &mut Criterion) {
    let mut group = group.benchmark_group("claude_code_hooks");
    group.throughput(criterion::Throughput::Elements(1));

    group.bench_function("map_payload/notification", |b| {
        b.iter(|| {
            let _ = map_hook_payload(NOTIFICATION);
        });
    });

    group.bench_function("map_payload/malformed", |b| {
        b.iter(|| {
            let _ = map_hook_payload("{not json");
        });
    });

    group.bench_function("redact_preview/long_message", |b| {
        b.iter(|| redact_preview("run the suite with token=abc123 password=hunter2 and a very long command line that needs truncation because it goes on and on and on"));
    });

    group.finish();
}

criterion_group!(benches, bench_hook_mapping);
criterion_main!(benches);
