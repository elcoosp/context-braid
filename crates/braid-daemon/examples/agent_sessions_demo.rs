//! The M72 session-identity walkthrough (`docs/milestones/M72.md`): stable
//! ids across restarts (A1), duplicate merges (T2), the honest lifecycle
//! (INV-15) and the uniform summaries (A3). Run with:
//! `cargo run -p braid-daemon --example agent_sessions_demo`.

use braid_daemon::agent_sessions::{SessionRegistry, SessionSeed};
use braid_model::session_identity::{SessionKind, compose_session_id};

fn main() {
    // A1: the identity grammar — no tab id, no epoch; a restart of the
    // browser or the daemon keeps the id for the same conversation.
    let id = compose_session_id(&SessionKind::Web, "brave", "default", "conv-77");
    println!("stable web id: {id}");
    println!(
        "stable cli id: {}",
        compose_session_id(&SessionKind::Cli, "claude-code", "default", "sess-9")
    );

    let mut registry = SessionRegistry::new();
    if registry
        .observe(
            &SessionSeed {
                kind: &SessionKind::Web,
                agent_id: "brave",
                profile: "default",
                conversation: "conv-77",
                repo: Some("api"),
                title: Some("export flow"),
            },
            1_000,
        )
        .is_none()
    {
        println!("the first observation must create the session");
    }

    // T2: the same conversation merges — started_at survives, activity
    // refreshes (the restart scenario).
    if let Some(merged) = registry.observe(
        &SessionSeed {
            kind: &SessionKind::Web,
            agent_id: "brave",
            profile: "default",
            conversation: "conv-77",
            repo: Some("api"),
            title: None,
        },
        2_000,
    ) {
        println!(
            "merged: started={} last_activity={}",
            merged.started_at_ms, merged.last_activity_ms
        );
    }

    // T1: the CLI derivation from a process signal.
    if registry
        .observe_cli_process("claude-code", 4242, Some("/code/api"), None, 2_100)
        .is_none()
    {
        println!("the cli session must derive from the process signal");
    }

    // T4: archive publishes the lifecycle event; the list is uniform (A3).
    let _ = registry.archive(&id, 2_200);
    for session in registry.list(None, None) {
        println!(
            "session kind={} id={} repo={:?} archived={}",
            session.kind_str(),
            session.id,
            session.repo,
            session.archived
        );
    }
}
