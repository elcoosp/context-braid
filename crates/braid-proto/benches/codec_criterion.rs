//! Criterion codec bench (M27 T1, `docs/milestones/M27.md`): the wire cost
//! of the line-delimited JSON protocol — one v1 `SyncTabs` burst and one v2
//! `tab.sync` envelope, serialized and re-parsed end to end. Runs with
//! `cargo bench -p braid-proto --bench codec_criterion`.

use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_proto::IpcMessage;
use braid_proto::v2::Envelope;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn v1_sync_tabs(tabs: usize) -> IpcMessage {
    IpcMessage::SyncTabs {
        browser: "chrome".into(),
        profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
        tabs: (0..tabs)
            .map(|i| TabContextPayload {
                browser: "chrome".into(),
                window_id: i64::try_from(i % 7).unwrap_or(0),
                tab_id: i64::try_from(i).unwrap_or(0),
                opener_tab_id: None,
                incognito: false,
                url: format!("https://chat.example.com/c/{i}"),
                title: format!("repo-{}: task", i % 25),
                context_snippet: "Path: /repos/repo-0".into(),
                status: AgentStatus::Working,
                is_focused: false,
                window_bounds: None,
                updated_at_ms: 1_760_000_000_000,
                adapter_health: None,
                task: None,
                tty: None,
                branch: None,
                conversation_id: None,
                remote_host: None,
            })
            .collect(),
    }
}

fn v2_tab_sync(tabs: usize) -> serde_json::Value {
    serde_json::json!({
        "v": 2, "id": "bench", "kind": "request", "method": "tab.sync",
        "params": {
            "browser": "chrome",
            "tabs": (0..tabs).map(|i| serde_json::json!({
                "browser": "chrome", "window_id": i % 7, "tab_id": i,
                "opener_tab_id": null, "incognito": false,
                "url": format!("https://chat.example.com/c/{i}"),
                "title": format!("repo-{}: task", i % 25),
                "context_snippet": "Path: /repos/repo-0",
                "status": "working", "is_focused": false,
                "window_bounds": null, "updated_at_ms": 1_760_000_000_000u64
            })).collect::<Vec<_>>()
        }
    })
}

fn bench_codec(c: &mut Criterion) {
    let mut group = c.benchmark_group("codec");

    let message = v1_sync_tabs(20);
    let wire = serde_json::to_string(&message).unwrap_or_default();
    group.bench_function("v1_sync_tabs_20_roundtrip", |b| {
        b.iter(|| {
            let text = serde_json::to_string(black_box(&message)).unwrap_or_default();
            let back: Result<IpcMessage, _> = serde_json::from_str(&text);
            black_box(back.is_ok());
        });
    });

    let envelope_wire = v2_tab_sync(20).to_string();
    group.bench_function("v2_envelope_20_tabs_parse", |b| {
        b.iter(|| {
            let parsed: Result<Envelope, _> =
                serde_json::from_str(black_box(envelope_wire.as_str()));
            black_box(parsed.is_ok());
        });
    });

    black_box(wire);
    group.finish();
}

criterion_group!(benches, bench_codec);
criterion_main!(benches);
