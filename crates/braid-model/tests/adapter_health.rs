//! M37 — adapter health checks and selector-rot detection
//! (`docs/milestones/M37.md`) T1: the runtime-computed
//! `adapter_health` rides on `TabContextPayload`, so the protocol seam must
//! be backward-compatible in both directions.
//!
//! Plan acceptance criteria pinned here (quoted from the milestone file):
//! - **T1** — "Each adapter declares canary assertions (e.g. composer
//!   exists, message list exists); runtime computes
//!   `adapter_health: ok | degraded | blind` and exposes it in the tab
//!   signal."
//!
//! The v0.2 extension never sends the field: a payload without it must
//! deserialize to `None`, and a v0.3 daemon must round-trip a blind report
//! without loss. Each test cites the milestone id it exercises so reviewers
//! can verify plan-fidelity against `docs/milestones/M37.md`.

use braid_model::{AdapterHealth, AdapterHealthState, AgentStatus, TabContextPayload};

fn legacy_payload_json() -> String {
    // The exact shape the v0.2 extension has always sent: no health field.
    serde_json::json!({
        "browser": "Brave",
        "window_id": 301,
        "tab_id": 402,
        "opener_tab_id": null,
        "incognito": false,
        "url": "https://chat.z.ai/c/demo",
        "title": "demo",
        "context_snippet": "fixture prompt",
        "status": "idle",
        "is_focused": false,
        "window_bounds": null,
        "updated_at_ms": 1_760_000_000_000_u64,
    })
    .to_string()
}

#[test]
fn m37_t1_legacy_payload_without_health_deserializes_to_none() -> Result<(), serde_json::Error> {
    let payload: TabContextPayload = serde_json::from_str(&legacy_payload_json())?;
    assert!(
        payload.adapter_health.is_none(),
        "a payload without adapter_health must deserialize to None (M37 T1 compat)"
    );
    Ok(())
}

#[test]
fn m37_t1_blind_health_round_trips_snake_case() -> Result<(), serde_json::Error> {
    let payload = TabContextPayload {
        browser: "Brave".into(),
        window_id: 301,
        tab_id: 402,
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai/c/demo".into(),
        title: "demo".into(),
        context_snippet: "fixture prompt".into(),
        status: AgentStatus::Working,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: 1_760_000_000_000,
        task: None,
        tty: None,
        branch: None,
        adapter_health: Some(AdapterHealth {
            state: AdapterHealthState::Blind,
            adapter_id: "zai".into(),
            failed_checks: vec!["prompt-bubble".into()],
        }),
        conversation_id: None,
        remote_host: None,
    };
    let encoded = serde_json::to_string(&payload)?;
    assert!(
        encoded.contains("\"adapter_health\""),
        "the field must be present on the wire"
    );
    assert!(
        encoded.contains("\"blind\""),
        "the state must be snake_case on the wire"
    );
    let decoded: TabContextPayload = serde_json::from_str(&encoded)?;
    assert_eq!(decoded.adapter_health, payload.adapter_health);
    Ok(())
}

#[test]
fn m37_t1_health_state_values_are_the_plan_grammar() -> Result<(), serde_json::Error> {
    // "runtime computes `adapter_health: ok | degraded | blind`" — exactly
    // these three states, serialized snake_case.
    for (state, wire) in [
        (AdapterHealthState::Ok, "\"ok\""),
        (AdapterHealthState::Degraded, "\"degraded\""),
        (AdapterHealthState::Blind, "\"blind\""),
    ] {
        let encoded = serde_json::to_string(&state)?;
        assert_eq!(encoded, wire, "unexpected wire form for {wire}");
    }
    Ok(())
}
