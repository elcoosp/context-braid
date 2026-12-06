//! M55 integration tests — Claude Code integration via hooks
//! (`docs/milestones/M55.md`).
//!
//! Test oracle: the acceptance criteria of `docs/milestones/M55.md`
//! (ROADMAP.md §7 Phase B), quoted per test for plan-fidelity:
//!
//! - **M55 A2** — "Uninstall restores the user's original settings
//!   byte-for-byte." (see `uninstall_restores_the_original_settings_byte_for_byte`)
//! - **M55 A3** — "Works with multiple concurrent sessions across repos."
//!   (see `concurrent_sessions_across_repos_are_tracked_separately`)
//! - **M55 T2** — hook events map to ASP states with repo/cwd and session
//!   id; sub-agents never end the main session's turn.
//!   (see `hook_payloads_map_to_asp_reports`)
//! - **M55 T3** — "notification templates ('Claude Code needs permission to
//!   run …' with a truncated, redacted command preview)".
//!   (see `hook_payloads_map_to_asp_reports`, `previews_are_truncated_and_redacted`)
//! - **M55 T4** — recorded hook payload fixtures drive every mapping test;
//!   the mapper never fails its caller (hooks must not block Claude Code).
//!
//! The fixtures under `tests/fixtures/claude-code/` are recorded hook
//! payloads (M55 T4); every mapping assertion reads them, not literals.

use braid_cli::claude_hooks::{
    HookOutcome, HookReport, UninstallReport, install_settings, map_hook_payload, preview_settings,
    redact_preview, uninstall_settings,
};
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> anyhow::Result<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/claude-code")
        .join(name);
    Ok(std::fs::read_to_string(path)?)
}

/// A fake `~/.claude/settings.json`: the pair keeps the tempdir alive for
/// the test's duration.
fn settings_fixture(body: &str) -> anyhow::Result<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir()?;
    let settings = dir.path().join("settings.json");
    std::fs::write(&settings, body)?;
    Ok((dir, settings))
}

/// M55 T2 — recorded hook payloads map onto the ASP contract: states per
/// event, the session id as the ASP session, the cwd as the location hint,
/// and notification events carrying the localized attention template.
#[test]
fn hook_payloads_map_to_asp_reports() -> anyhow::Result<()> {
    // SessionStart opens the session working.
    let report = map_hook_payload(&fixture("session-start.json")?)?
        .ok_or_else(|| anyhow::anyhow!("session start reports"))?;
    assert_eq!(report.state, braid_proto::v2::AspState::Working);
    assert_eq!(report.agent, "claude-code");
    assert_eq!(
        report.session_id, "a1b2c3d4-e5f6-7890-abcd-ef1234567890",
        "the hook's session id drives the ASP session identity"
    );
    assert_eq!(
        report.cwd.as_deref(),
        Some("/Users/me/Repos/demo"),
        "the hook's cwd is the location hint (resolved through the git root)"
    );
    assert!(report.title.is_none(), "no template outside attention");

    // PostToolUse keeps working (the session is executing).
    let report = map_hook_payload(&fixture("post-tool-use.json")?)?
        .ok_or_else(|| anyhow::anyhow!("tool use reports"))?;
    assert_eq!(report.state, braid_proto::v2::AspState::Working);

    // Notification (permission prompt) → needs_attention with the
    // localized template carrying the truncated, redacted preview (T3).
    let report = map_hook_payload(&fixture("notification-permission.json")?)?
        .ok_or_else(|| anyhow::anyhow!("permission prompt reports"))?;
    assert_eq!(report.state, braid_proto::v2::AspState::NeedsAttention);
    let title = report
        .title
        .ok_or_else(|| anyhow::anyhow!("attention template present"))?;
    assert!(
        title.contains("needs permission"),
        "T3 template shape: '{title}'"
    );
    assert!(
        title.contains("use Bash"),
        "the hook message rides the template: '{title}'"
    );

    // Stop → completed; SessionEnd → idle.
    let report =
        map_hook_payload(&fixture("stop.json")?)?.ok_or_else(|| anyhow::anyhow!("stop reports"))?;
    assert_eq!(report.state, braid_proto::v2::AspState::Completed);
    let report = map_hook_payload(&fixture("session-end.json")?)?
        .ok_or_else(|| anyhow::anyhow!("session end reports"))?;
    assert_eq!(report.state, braid_proto::v2::AspState::Idle);

    // Sub-agent stop keeps the main session working (T2: sub-agents never
    // end the parent's turn).
    let report = map_hook_payload(&fixture("subagent-stop.json")?)?
        .ok_or_else(|| anyhow::anyhow!("subagent stop reports"))?;
    assert_eq!(report.state, braid_proto::v2::AspState::Working);
    Ok(())
}

/// M55 T3/T4 — previews are truncated and redacted: control characters and
/// credential-shaped assignments never reach the cockpit title.
#[test]
fn previews_are_truncated_and_redacted() {
    let long = "a".repeat(200);
    let preview = redact_preview(&long);
    assert!(preview.len() <= 100, "bounded preview: {}", preview.len());

    let leaked = redact_preview("use Bash with token=abc123 and password=hunter2");
    assert!(
        !leaked.contains("abc123") && !leaked.contains("hunter2"),
        "credential-shaped material is stripped: '{leaked}'"
    );

    let multiline = redact_preview("run\rdirective\nrm -rf /");
    assert!(
        !multiline.contains('\n') && !multiline.contains('\r'),
        "control characters are collapsed: '{multiline}'"
    );
}

/// The malformed/no-op paths (M55 T4): a hook must never fail its caller —
/// mapping failures surface to `braid agent hook`, which exits 0 regardless.
#[test]
fn malformed_payloads_are_skipped_silently() -> anyhow::Result<()> {
    assert!(
        map_hook_payload("not json at all").is_err(),
        "malformed JSON is a mapping error the entry point swallows"
    );
    let no_session = r#"{"cwd": "/tmp", "hook_event_name": "Stop"}"#;
    assert!(
        map_hook_payload(no_session)?.is_none(),
        "a payload without a session id produces no report"
    );
    Ok(())
}

/// M55 T1 — install merges the hook entries (backing up the original), the
/// preview shows exactly what would be added, and a second install is
/// idempotent.
#[test]
fn install_merges_hooks_idempotently_with_backup() -> anyhow::Result<()> {
    let (_dir, settings) = settings_fixture(r#"{"model": "opus"}"#)?;
    let braid_bin = Path::new("/usr/local/bin/braid");

    let report = install_settings(&settings, braid_bin)?;
    assert!(report.installed_events.len() >= 6, "hook events merged");
    assert!(
        report.backup.is_some(),
        "the original settings are backed up"
    );

    // The backup is the original, byte-for-byte.
    let backup = report
        .backup
        .ok_or_else(|| anyhow::anyhow!("backup recorded"))?;
    assert_eq!(
        std::fs::read(&backup)?,
        br#"{"model": "opus"}"#,
        "the backup preserves the caller's file exactly"
    );

    // The merged settings keep the pre-existing keys and add our hooks.
    let merged: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&settings)?)?;
    assert_eq!(merged["model"], "opus", "unrelated keys are preserved");
    assert!(
        merged["hooks"]["SessionStart"][0]["hooks"][0]["command"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("command entry"))?
            .starts_with("/usr/local/bin/braid agent hook"),
        "the pinned binary path is the hook command"
    );

    // Idempotent: a second install adds nothing and keeps the original backup.
    let first_backup = std::fs::read(&backup)?;
    let again = install_settings(&settings, braid_bin)?;
    assert!(
        again.installed_events.is_empty(),
        "our entries already present: nothing to add"
    );
    assert_eq!(
        std::fs::read(&backup)?,
        first_backup,
        "the original backup is never overwritten"
    );

    // The preview matches what is installed (T1 diff preview).
    let preview = preview_settings(&settings, braid_bin)?;
    assert!(
        preview.is_empty() || !preview.contains("SessionStart"),
        "nothing left to preview after install"
    );
    Ok(())
}

/// M55 A2 — "Uninstall restores the user's original settings byte-for-byte."
#[test]
fn uninstall_restores_the_original_settings_byte_for_byte() -> anyhow::Result<()> {
    let original = br#"{"model": "opus", "hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "echo mine"}]}]}}"#;
    let (_dir, settings) = settings_fixture(std::str::from_utf8(original)?)?;
    let braid_bin = Path::new("/usr/local/bin/braid");

    install_settings(&settings, braid_bin)?;
    let merged = std::fs::read_to_string(&settings)?;
    assert!(
        merged.contains("braid agent hook"),
        "the integration is installed"
    );
    assert!(
        merged.contains("echo mine"),
        "the user's own hooks survive the merge"
    );

    let report: UninstallReport = uninstall_settings(&settings)?;
    assert!(report.restored, "the backup was restored");
    assert_eq!(
        std::fs::read(&settings)?,
        original,
        "M55 A2: byte-for-byte restoration"
    );
    Ok(())
}

/// M55 A3 — "Works with multiple concurrent sessions across repos": two
/// hook payloads with distinct session ids and cwds surface as two cockpit
/// sessions in their own repositories.
///
/// Multi-thread runtime: the blocking `DaemonClient` (std socket, the M19
/// CLI pattern) must never share a thread with the async serve loop.
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_sessions_across_repos_are_tracked_separately() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let repos_root = root.path().join("Repos");
    for name in ["alpharepo", "betarepo"] {
        let repo_dir = repos_root.join(name);
        std::fs::create_dir_all(&repo_dir)?;
        gix::init(&repo_dir)?;
    }
    let socket = root.path().join("braid.sock");
    let mut config = braid_model::BraidConfig::default();
    config.daemon.socket_path = socket.to_string_lossy().into_owned();
    config.repos.root_dir = repos_root.to_string_lossy().into_owned();
    config.notifications.min_working_ms = 0;

    let platform = braid_platform::FakePlatform::new();
    let (push_tx, _) = tokio::sync::broadcast::channel(16);
    let daemon = braid_daemon::Daemon::start(config, push_tx, platform.handles()).await?;
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let registry = daemon.registry.clone();
    tokio::spawn(async move {
        let _ = braid_daemon::server::serve(listener, registry).await;
    });
    let mut deadline = 100;
    while !socket.exists() && deadline > 0 {
        deadline -= 1;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    // Two concurrent hook reporters in two repos (the cwd hints exist so
    // the daemon resolves them through the git root).
    for (repo_dir, session) in [
        (repos_root.join("alpharepo"), "session-alpha"),
        (repos_root.join("betarepo"), "session-beta"),
    ] {
        let payload = serde_json::json!({
            "session_id": session,
            "cwd": repo_dir.to_string_lossy(),
            "hook_event_name": "SessionStart",
        })
        .to_string();
        let report = map_hook_payload(&payload)?.ok_or_else(|| anyhow::anyhow!("reports"))?;
        let outcome = HookReport::deliver(&socket, &report);
        assert!(outcome.delivered(), "the report reached the daemon");
    }

    // Both sessions surface in the cockpit, each under its own repo.
    let mut client = braid_cli::query::DaemonClient::connect(&socket)?;
    let payload = client.dashboard()?;
    let mut alpha = 0;
    let mut beta = 0;
    for project in &payload.projects {
        for tab in &project.tabs {
            if tab.browser != "claude-code" {
                continue;
            }
            match project.repo_name.as_str() {
                "alpharepo" => alpha += 1,
                "betarepo" => beta += 1,
                _ => {}
            }
        }
    }
    assert_eq!(alpha, 1, "the alpha session is grouped under alpharepo");
    assert_eq!(beta, 1, "the beta session is grouped under betarepo");
    Ok(())
}

/// M55 T4/T2 — the hook entry point's deliver path is a silent no-op
/// without a daemon (hooks must never block Claude Code).
#[test]
fn hook_entry_is_a_silent_noop_without_a_daemon() -> anyhow::Result<()> {
    let payload = fixture("session-start.json")?;
    let absent_socket = std::env::temp_dir().join("braid-m55-no-such-socket.sock");
    let _ = std::fs::remove_file(&absent_socket);
    let report =
        map_hook_payload(&payload)?.ok_or_else(|| anyhow::anyhow!("session start maps"))?;
    let outcome = HookReport::deliver(&absent_socket, &report);
    assert!(!outcome.delivered(), "nothing delivered without a daemon");
    assert!(matches!(outcome, HookOutcome::Skipped), "a clean skip");
    Ok(())
}

/// M55 T1 — the preview shows the entries install would add.
#[test]
fn settings_report_previews_are_actionable() -> anyhow::Result<()> {
    let (_dir, settings) = settings_fixture("{}")?;
    let braid_bin = Path::new("/usr/local/bin/braid");
    let preview = preview_settings(&settings, braid_bin)?;
    assert!(
        preview.contains("SessionStart") && preview.contains("braid agent hook"),
        "the preview shows the entries install would add:\n{preview}"
    );
    let installed = install_settings(&settings, braid_bin)?;
    assert!(installed.installed_events.len() >= 6);
    Ok(())
}
