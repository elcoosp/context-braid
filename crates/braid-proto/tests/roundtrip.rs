//! Round-trip check for the wire format: every IPC message must survive a
//! serde JSON round trip with its `type` tag intact. This is the contract the
//! browser extension host and the Raycast client depend on; schema-first
//! generation (M6) will be validated against the same fixtures.

use braid_proto::IpcMessage;
use serde_json::Value;
use std::error::Error;

fn roundtrip(msg: &IpcMessage) -> Result<Value, Box<dyn Error>> {
    let json = serde_json::to_string(msg)?;
    let value: Value = serde_json::from_str(&json)?;
    let back: IpcMessage = serde_json::from_value(value.clone())?;
    let re_json = serde_json::to_string(&back)?;
    assert_eq!(
        json, re_json,
        "round trip changed the wire representation: {json} -> {re_json}"
    );
    Ok(value)
}

#[test]
fn snake_case_type_tags_survive_a_json_round_trip() -> Result<(), Box<dyn Error>> {
    let v = roundtrip(&IpcMessage::GetDashboard)?;
    assert_eq!(v["type"], "get_dashboard");

    let v = roundtrip(&IpcMessage::SyncTabs {
        browser: "brave".into(),
        profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
        tabs: Vec::new(),
    })?;
    assert_eq!(v["type"], "sync_tabs");

    let v = roundtrip(&IpcMessage::ToggleRepoMute {
        repo_name: "demo".into(),
        duration_ms: 1_800_000,
    })?;
    assert_eq!(v["type"], "toggle_repo_mute");

    let v = roundtrip(&IpcMessage::BrowserCommand {
        commands: vec![braid_proto::BrowserCommand {
            action: "focus_tab".into(),
            profile_id: braid_proto::DEFAULT_PROFILE_ID.to_string(),
            window_id: 1,
            tab_id: 42,
        }],
    })?;
    assert_eq!(v["type"], "browser_command");
    assert_eq!(v["commands"][0]["action"], "focus_tab");

    let v = roundtrip(&IpcMessage::Ack)?;
    assert_eq!(v["type"], "ack");
    Ok(())
}
