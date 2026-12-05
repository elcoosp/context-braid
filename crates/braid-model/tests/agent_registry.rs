//! M53 T2 — agent signature database (`docs/milestones/M53.md`): YAML in the
//! registry, matched against process samples (executable name, argv patterns,
//! node/python wrapper detection).
//!
//! Milestone acceptance criterion pinned here (quote for plan-fidelity):
//! - **M53 A1** — "Launching `claude`, `codex`, `gemini` or `aider` in a repo
//!   directory produces a session mapped to that repo within 2 s." The
//!   signature database is the mapping half of that contract: every CLI agent
//!   the roadmap names (M56) must be recognizable from its process traces.

use anyhow::Context as _;
use braid_model::agent_registry::{AgentProcessEvent, AgentSignatureRegistry};

fn registry() -> AgentSignatureRegistry {
    AgentSignatureRegistry::builtin().clone()
}

#[test]
fn builtin_registry_parses_the_embedded_yaml_database() {
    let registry = registry();
    assert_eq!(
        registry.schema, "context-braid/agent-signatures",
        "the YAML database carries its schema marker"
    );
    assert_eq!(registry.schema_version, 1);
    let ids: Vec<&str> = registry.signatures.iter().map(|s| s.id.as_str()).collect();
    for expected in [
        "claude-code",
        "codex-cli",
        "gemini-cli",
        "aider",
        "goose",
        "opencode",
    ] {
        assert!(
            ids.contains(&expected),
            "signature {expected} missing from the built-in registry (found {ids:?})"
        );
    }
}

#[test]
fn recognizes_every_roadmap_cli_agent_by_executable_name() -> anyhow::Result<()> {
    let registry = registry();
    // A1 names claude, codex, gemini and aider; M56 adds goose and opencode.
    for (exe, expected) in [
        ("claude", "claude-code"),
        ("codex", "codex-cli"),
        ("gemini", "gemini-cli"),
        ("aider", "aider"),
        ("goose", "goose"),
        ("opencode", "opencode"),
    ] {
        let matched = registry
            .match_process(exe, &[])
            .ok_or_else(|| anyhow::anyhow!("{exe} must match a built-in signature"))?;
        assert_eq!(matched.id, expected, "{exe} maps to {expected}");
    }
    Ok(())
}

#[test]
fn recognizes_agents_running_under_node_or_python_wrappers() -> anyhow::Result<()> {
    let registry = registry();
    // Wrapper detection: the exe is a runtime, the argv carries the agent.
    let node_argv = vec![
        String::from("/usr/local/bin/node"),
        String::from("/usr/local/lib/node_modules/@anthropic-ai/claude-code/cli.js"),
        String::from("--resume"),
    ];
    let matched = registry
        .match_process("node", &node_argv)
        .ok_or_else(|| anyhow::anyhow!("claude-code under node must be recognized"))?;
    assert_eq!(matched.id, "claude-code");

    let python_argv = vec![
        String::from("/usr/bin/python3"),
        String::from("/usr/local/bin/aider"),
        String::from("--model"),
    ];
    let matched = registry
        .match_process("python3", &python_argv)
        .ok_or_else(|| anyhow::anyhow!("aider under python3 must be recognized"))?;
    assert_eq!(matched.id, "aider");
    Ok(())
}

#[test]
fn ordinary_runtimes_without_agent_argv_do_not_match() {
    let registry = registry();
    let argv = vec![
        String::from("/usr/local/bin/node"),
        String::from("server.js"),
    ];
    assert!(
        registry.match_process("node", &argv).is_none(),
        "a plain node process is not an agent (no argv pattern hit)"
    );
    assert!(
        registry.match_process("bash", &[]).is_none(),
        "unknown executables never match"
    );
}

#[test]
fn process_arguments_are_never_stored_in_the_registry() -> anyhow::Result<()> {
    // M53 A2 (privacy): argv patterns are match-time only; the signature
    // database holds patterns, never observed values.
    let registry = registry();
    let argv = vec![
        String::from("claude"),
        String::from("--api-key=sk-super-secret"),
    ];
    let matched = registry
        .match_process("claude", &argv)
        .ok_or_else(|| anyhow::anyhow!("claude must match a built-in signature"))?;
    assert_eq!(matched.id, "claude-code");
    let dump = format!("{registry:?}");
    assert!(
        !dump.contains("sk-super-secret"),
        "observed argv must never enter the registry state"
    );
    Ok(())
}

#[test]
fn custom_databases_reject_unknown_schema_or_empty_signature_lists() -> anyhow::Result<()> {
    let broken_schema = "schema: something/else\nschemaVersion: 1\nsignatures: []\n";
    assert!(AgentSignatureRegistry::from_yaml_str(broken_schema).is_err());
    let empty = "schema: context-braid/agent-signatures\nschemaVersion: 1\nsignatures: []\n";
    assert!(AgentSignatureRegistry::from_yaml_str(empty).is_err());
    let valid = "schema: context-braid/agent-signatures\nschemaVersion: 1\nsignatures:\n  - id: test-agent\n    display: Test\n    exeNames:\n      - test-agent-bin\n";
    let custom = AgentSignatureRegistry::from_yaml_str(valid).context("valid YAML must parse")?;
    assert_eq!(custom.signatures.len(), 1);
    assert_eq!(custom.signatures[0].id, "test-agent");
    Ok(())
}

#[test]
fn agent_process_events_serialize_with_their_full_context() -> anyhow::Result<()> {
    // M53 T3: `process.agent.started` carries (pid, tty, cwd, repo, agent_id).
    let started = AgentProcessEvent::Started {
        pid: 4242,
        agent_id: String::from("aider"),
        repo: Some(std::path::PathBuf::from("/home/z/repos/demo")),
        cwd: Some(std::path::PathBuf::from("/home/z/repos/demo/sub")),
        tty: Some(String::from("/dev/pts/3")),
        at_ms: 1_765_000_000_000,
    };
    let json = serde_json::to_string(&started)?;
    assert!(json.contains("\"started\""), "tagged snake_case kind");
    assert!(json.contains("\"agent_id\":\"aider\""));
    assert!(json.contains("\"repo\":\"/home/z/repos/demo\""));
    assert!(json.contains("\"tty\":\"/dev/pts/3\""));

    let stopped = AgentProcessEvent::Stopped {
        pid: 4242,
        agent_id: String::from("aider"),
        at_ms: 1_765_000_000_500,
    };
    let json = serde_json::to_string(&stopped)?;
    assert!(json.contains("\"stopped\""));
    Ok(())
}
