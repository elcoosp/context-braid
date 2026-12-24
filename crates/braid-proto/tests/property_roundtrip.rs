//! M6 T4 property test: random protocol values Rust → JSON → (TS validator,
//! via the Node harness in `packages/client/tests/client/roundtrip.test.ts`).
//!
//! A seeded, deterministic generator produces ~200 random `Envelope` values
//! with real method params/results; each value must survive
//! `serde_json::to_string` → `from_str` unchanged (Rust-side round-trip), and
//! the generated JSONL fixture (written when `PROTOCOL_SAMPLES_OUT` is set,
//! materialized once into `packages/client/tests/fixtures/samples.jsonl`)
//! must pass the TS zod validators.

use braid_model::domain::{AgentStatus, TabContextPayload};
use braid_proto::v2::{
    ClientRole, ConfigSetParams, DashboardPayload, DashboardSubscribeParams, Envelope,
    EnvelopeKind, FocusCommand, ProtocolError, RepoMuteParams, RepoOpenParams, RepoOpenTarget,
    RepoSetRootParams, SessionOpenParams, SessionPingResult, TabFocusEvent, TabFocusParams,
    TabSyncParams, TabSyncResult,
};

/// Deterministic xorshift so the fixture is stable across runs.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }

    fn word(&mut self, _seed: &str, len: usize) -> String {
        let mut s = String::new();
        for _ in 0..len {
            let b = (self.next() % 26) as u8;
            s.push((b'a' + b) as char);
        }
        s
    }

    fn number(&mut self) -> i64 {
        i64::try_from(self.next() % 1_000_000).unwrap_or(0)
    }
}

fn random_tab(rng: &mut Rng, i: u64) -> TabContextPayload {
    let statuses = [
        AgentStatus::Idle,
        AgentStatus::Working,
        AgentStatus::NeedsAttention,
        AgentStatus::Completed,
    ];
    TabContextPayload {
        browser: ["brave", "chrome", "zed", "cursor", "editor"]
            [usize::try_from(rng.below(5)).unwrap_or(0)]
        .into(),
        window_id: i64::try_from(rng.below(10)).unwrap_or(0),
        tab_id: i64::try_from(i).unwrap_or(0),
        opener_tab_id: if rng.below(2) == 0 {
            None
        } else {
            Some(i64::try_from(rng.below(100)).unwrap_or(0))
        },
        incognito: rng.below(2) == 0,
        url: format!("https://{}.example/{}", rng.word("u", 6), rng.below(1000)),
        title: rng.word("t", 12),
        context_snippet: rng.word("s", 8),
        status: statuses[usize::try_from(rng.below(4)).unwrap_or(0)],
        is_focused: rng.below(2) == 0,
        window_bounds: if rng.below(2) == 0 {
            None
        } else {
            Some(braid_model::domain::WindowBounds {
                left: 0.0,
                top: 0.0,
                width: f64::from(u16::try_from(rng.below(4000)).unwrap_or(0)),
                height: f64::from(u16::try_from(rng.below(3000)).unwrap_or(0)),
            })
        },
        updated_at_ms: 1_760_000_000_000u64 + rng.below(100_000),
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn random_params(rng: &mut Rng, method: &str, i: u64) -> serde_json::Value {
    match method {
        "session.open" => serde_json::to_value(SessionOpenParams {
            role: [
                ClientRole::Extension,
                ClientRole::Raycast,
                ClientRole::Cli,
                ClientRole::App,
                ClientRole::Plugin,
            ][usize::try_from(rng.below(5)).unwrap_or(0)],
            client_version: Some(format!("0.2.{}", rng.below(10))),
            accept: vec!["v2".into()],
            // M23 T1: the identity fields join the round-trip surface.
            component: Some("extension".into()),
            protocol_min: Some("v1".into()),
            protocol_max: Some("v2".into()),
        })
        .unwrap_or_default(),
        "session.ping" => serde_json::to_value(SessionPingResult {
            server_time_ms: 1_760_000_000_000u64 + rng.below(1000),
        })
        .unwrap_or_default(),
        "tab.sync" => serde_json::to_value(TabSyncParams {
            browser: "brave".into(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            tabs: (0..rng.below(4))
                .map(|k| random_tab(rng, i * 10 + k))
                .collect(),
        })
        .unwrap_or_default(),
        "tab.sync.result" => serde_json::to_value(TabSyncResult {
            accepted: u32::try_from(rng.below(100)).unwrap_or(0),
            deduplicated: u32::try_from(rng.below(100)).unwrap_or(0),
        })
        .unwrap_or_default(),
        "tab.focus" => serde_json::to_value(TabFocusParams {
            browser: "brave".into(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            window_id: i64::try_from(rng.below(50)).unwrap_or(0),
            tab_id: i64::try_from(rng.below(500)).unwrap_or(0),
        })
        .unwrap_or_default(),
        "tab.focus.event" => serde_json::to_value(TabFocusEvent {
            browser: "brave".into(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            commands: vec![FocusCommand {
                action: "focus_tab".into(),
                profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
                window_id: i64::try_from(rng.below(50)).unwrap_or(0),
                tab_id: i64::try_from(rng.below(500)).unwrap_or(0),
            }],
        })
        .unwrap_or_default(),
        "dashboard.get" => serde_json::to_value(DashboardPayload {
            projects: Vec::new(),
            sessions: Vec::new(),
        })
        .unwrap_or_default(),
        "dashboard.subscribe" => serde_json::to_value(DashboardSubscribeParams {
            include_snapshot: Some(rng.below(2) == 0),
        })
        .unwrap_or_default(),
        "repo.open" => serde_json::to_value(RepoOpenParams {
            repo_path: format!("/repos/{}", rng.word("r", 8)),
            target: [RepoOpenTarget::Editor, RepoOpenTarget::Terminal]
                [usize::try_from(rng.below(2)).unwrap_or(0)],
        })
        .unwrap_or_default(),
        "repo.mute" => serde_json::to_value(RepoMuteParams {
            repo_name: rng.word("m", 6),
            duration_ms: rng.below(3_600_000),
        })
        .unwrap_or_default(),
        "repo.set_root" => serde_json::to_value(RepoSetRootParams {
            root_dir: format!("~/repos/{}", rng.word("d", 5)),
        })
        .unwrap_or_default(),
        "config.set" => serde_json::to_value(ConfigSetParams {
            auto_download_zip: Some(rng.below(2) == 0),
            terminal: None,
            favorite_editor: Some(
                ["zed", "cursor", "vscode"][usize::try_from(rng.below(3)).unwrap_or(0)].into(),
            ),
            notify_when_focused: Some(rng.below(2) == 0),
            // M100's additive privacy flag joins the round-trip corpus: the
            // proptest must keep exercising the field the wire carries.
            spotlight_indexing: Some(rng.below(2) == 0),
            // M114's sound pipeline and M117's Focus map ride the same
            // corpus — every field the wire carries round-trips.
            sound_default: Some(
                ["system", "silent", "glass"][usize::try_from(rng.below(3)).unwrap_or(0)].into(),
            ),
            sound_per_kind: if rng.below(2) == 0 {
                Some(
                    [("needs_attention".to_string(), "glass".to_string())]
                        .into_iter()
                        .collect(),
                )
            } else {
                None
            },
            sound_rate_limit_ms: Some(rng.below(5_000)),
            focus_map: if rng.below(2) == 0 {
                Some(
                    [("Work".to_string(), "calm".to_string())]
                        .into_iter()
                        .collect(),
                )
            } else {
                None
            },
        })
        .unwrap_or_default(),
        _ => serde_json::json!({ "k": rng.number() }),
    }
}

const METHODS: &[&str] = &[
    "session.open",
    "session.ping",
    "tab.sync",
    "tab.sync.result",
    "tab.focus",
    "tab.focus.event",
    "dashboard.get",
    "dashboard.subscribe",
    "repo.open",
    "repo.mute",
    "repo.set_root",
    "config.set",
];

fn random_envelope(rng: &mut Rng, i: u64) -> Envelope {
    let kind = [
        EnvelopeKind::Request,
        EnvelopeKind::Response,
        EnvelopeKind::Event,
        EnvelopeKind::Error,
    ][usize::try_from(rng.below(4)).unwrap_or(0)];
    let method = METHODS[usize::try_from(rng.below(METHODS.len() as u64)).unwrap_or(0)];
    let mut envelope = Envelope {
        v: 2,
        id: format!("id-{i}"),
        kind,
        method: None,
        event: None,
        params: None,
        result: None,
        error: None,
        data: None,
        ts: None,
    };
    match kind {
        EnvelopeKind::Request => {
            // Requests only carry param-shaped payloads; `.result` keys are
            // response-only fixtures.
            let method_key = method.trim_end_matches(".result");
            envelope.method = Some(method_key.into());
            envelope.params = Some(random_params(rng, method_key, i));
        }
        EnvelopeKind::Response => {
            // Fixture metadata: responses normally correlate by id only, but
            // the samples carry the method so the TS harness can pick the
            // typed validator for `result`.
            envelope.method = Some(method.into());
            envelope.result = Some(random_params(rng, method, i));
        }
        EnvelopeKind::Event => {
            envelope.event = Some(
                ["dashboard.updated", "tab.updated", "session.heartbeat"]
                    [usize::try_from(rng.below(3)).unwrap_or(0)]
                .into(),
            );
            envelope.ts = Some(1_760_000_000_000u64 + rng.below(100_000));
            envelope.params = Some(random_params(rng, method, i));
        }
        EnvelopeKind::Error => {
            envelope.error = Some(ProtocolError {
                code: u16::try_from(1000 + rng.below(5000)).unwrap_or(1000),
                message: rng.word("err", 10),
                data: None,
                // M29 registry fields stay absent here; the roundtrip covers
                // the wire shape (they are skip-serializing Options).
                title: None,
                doc: None,
                remedy: None,
            });
        }
    }
    envelope
}

#[test]
fn protocol_values_roundtrip_through_json_and_feed_the_ts_fixture() -> Result<(), String> {
    let mut rng = Rng(0x5eed_1234_abcd_ef01);
    let mut lines = Vec::new();
    for i in 0..200u64 {
        let envelope = random_envelope(&mut rng, i);
        // Rust-side property: serde round-trip preserves the value exactly.
        let json = serde_json::to_string(&envelope).map_err(|err| format!("serialize: {err}"))?;
        let back: Envelope =
            serde_json::from_str(&json).map_err(|err| format!("deserialize: {err}"))?;
        let re_json = serde_json::to_string(&back).map_err(|err| format!("re-serialize: {err}"))?;
        assert_eq!(
            json, re_json,
            "envelope {i} must round-trip byte-identically"
        );
        lines.push(json);
    }

    // Materialize the fixture for the Node harness when asked to (run once
    // with PROTOCOL_SAMPLES_OUT=…; the file is committed).
    if let Ok(out) = std::env::var("PROTOCOL_SAMPLES_OUT") {
        std::fs::write(&out, format!("{}\n", lines.join("\n")))
            .map_err(|err| format!("write samples fixture: {err}"))?;
        eprintln!("wrote {} samples to {out}", lines.len());
    }
    Ok(())
}
