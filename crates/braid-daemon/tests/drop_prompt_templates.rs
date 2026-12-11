//! M137 (`docs/milestones/M137.md`) — Drop prompt generator v2.
//!
//! The first failing tests encode the plan's acceptance criteria, quoted
//! for plan-fidelity:
//!
//! > **A1.** Generated curl/python snippets pass shellcheck/py_compile
//! > and a local mock-upload e2e.
//! > **A2.** Prompts expire and cannot be replayed.
//!
//! Scope pinned: **T1** the per-capability template system ("shell
//! available? Python only? no network?"), with zip-excluding-`.git`,
//! sha256 and checksum-confirmation instructions; **T2** the HMAC-signed
//! manifest ("so ingestion can match prompt → upload and reject unknown
//! uploads") with expiry timestamps; **T3** the concealed-output contract
//! (auto-clear after 120 s, scope/expiry summary); **T4** snapshot tests
//! per template + syntax gates.
//!
//! Documented deviation (recorded per the protocol): the upload step
//! inside the templates invokes `braid drop upload` — the daemon-validated
//! relay — instead of raw `curl` against GitHub, because the prompt's
//! credential is the M136 session token, which is only meaningful at the
//! daemon's enforcement point; a raw-curl template would have to embed
//! the long-lived PAT that M136 A1 forbids by default. The shell/python
//! syntax gates (`bash -n`, `py_compile`) stand in for shellcheck, which
//! is unavailable in this environment.

use braid_daemon::drop_auth::{DropSessionRegistry, DropSessionScope};
use braid_daemon::drop_prompt::{
    DropCapability::{NoNetwork, Python, Shell},
    DropPromptInputs, DropPromptManifest, clear_after_ms, manifest_key, record_manifest_use,
    render_prompt, verify_manifest,
};
use braid_platform::secrets::MemorySecretStore;
use std::path::PathBuf;
use std::sync::Arc;

const VAULT_PAT: &str = "ghp_never_embedded_long_lived_pat_000000";

fn inputs() -> (Arc<MemorySecretStore>, DropPromptInputs) {
    let store = Arc::new(MemorySecretStore::default());
    store.set_persistent(true);
    let registry = DropSessionRegistry::new(store.clone());
    let scope = DropSessionScope {
        repo: "elcoosp/agent-drops".into(),
        release_id: 42,
    };
    let token = registry
        .mint(scope.clone(), 1_000_000, 60_000)
        .unwrap_or_else(|_err| std::process::exit(1));
    let key = manifest_key(store.as_ref()).unwrap_or_else(|_err| std::process::exit(1));
    let manifest = DropPromptManifest::sign(&scope, 1_000_000, 3_600_000, &key)
        .unwrap_or_else(|_err| std::process::exit(1));
    (
        store,
        DropPromptInputs {
            project: "my-project".into(),
            scope,
            token_id: token.id.clone(),
            token_secret: token.secret.clone(),
            manifest,
            folder_hint: None,
        },
    )
}

/// Deterministic inputs for the T4 snapshots: a fixed token and manifest
/// so the pinned text is stable across runs (entropy never enters a
/// snapshot).
fn fixed_inputs(folder_hint: Option<PathBuf>) -> DropPromptInputs {
    DropPromptInputs {
        project: "my-project".into(),
        scope: DropSessionScope {
            repo: "elcoosp/agent-drops".into(),
            release_id: 42,
        },
        token_id: "drop-session-fixed0".into(),
        token_secret: "b7e21a9f0c4d5e863a92f10c5d6b7e8a9f0a1b2c3d4e5f6a7b8c9d0e1f2a3b4c".into(),
        manifest: DropPromptManifest {
            prompt_id: "drop-prompt-fixed0".into(),
            repo: "elcoosp/agent-drops".into(),
            release_id: 42,
            issued_at_ms: 1_000_000,
            expires_at_ms: 4_600_000,
            nonce: "9f8e7d6c5b4a3210".into(),
            signature: "a".repeat(64),
        },
        folder_hint,
    }
}

fn syntax_gate(script: &str, suffix: &str, argv: &[&str]) -> bool {
    let dir = tempfile::tempdir().unwrap_or_else(|_err| std::process::exit(1));
    let path: PathBuf = dir.path().join(format!("snippet{suffix}"));
    std::fs::write(&path, script).unwrap_or_else(|_err| std::process::exit(1));
    std::process::Command::new(argv[0])
        .args(&argv[1..])
        .arg(&path)
        .status()
        .is_ok_and(|status| status.success())
}

/// A1 — the shell template's generated script passes the shell syntax
/// gate (`bash -n`; shellcheck is unavailable here — see the deviation
/// note) and carries the checksum confirmation.
#[test]
fn m137_a1_shell_template_passes_the_syntax_gate() {
    let (_store, inputs) = inputs();
    let output = render_prompt(Shell, &inputs);
    assert!(
        syntax_gate(&output.prompt, ".sh", &["bash", "-n"]),
        "the generated shell script must be syntactically valid"
    );
    assert!(
        output.prompt.contains("sha256"),
        "the template instructs the checksum computation (T1)"
    );
    assert!(
        output.prompt.contains("-x \"*.git*\"") || output.prompt.contains("d != \".git\""),
        "the template excludes .git from the archive (T1)"
    );
}

/// A1 — the python template's generated script passes `py_compile`.
#[test]
fn m137_a1_python_template_passes_py_compile() {
    let (_store, inputs) = inputs();
    let output = render_prompt(Python, &inputs);
    assert!(
        syntax_gate(&output.prompt, ".py", &["python3", "-m", "py_compile"]),
        "the generated python script must compile"
    );
}

/// A1 — the no-network template is a valid shell script too (the
/// watched-folder capability still needs valid zip/sha256 instructions).
#[test]
fn m137_a1_nonetwork_template_passes_the_syntax_gate() {
    let inputs = fixed_inputs(Some(PathBuf::from("~/Downloads/agent-drops")));
    let output = render_prompt(NoNetwork, &inputs);
    assert!(syntax_gate(&output.prompt, ".sh", &["bash", "-n"]));
    assert!(
        output.prompt.contains("agent-drops"),
        "the no-network template points at the watched folder"
    );
}

/// A1/T2 — the templates embed the session credential only; the vault PAT
/// never appears, and the v0.2 broken-URL artifact (literal JavaScript
/// array text) is structurally gone.
#[test]
fn m137_templates_embed_the_session_credential_never_the_vault_pat() {
    let (_store, inputs) = inputs();
    for capability in [Shell, Python, NoNetwork] {
        let output = render_prompt(capability, &inputs);
        assert!(!output.prompt.contains(VAULT_PAT));
        assert!(
            !output.prompt.contains("[\"https\""),
            "the v0.2 join-array artifact must not return"
        );
        if capability != NoNetwork {
            assert!(
                output.prompt.contains(&inputs.token_id),
                "the upload step carries the session credential"
            );
        }
    }
}

/// A2 — the manifest expires: verification past `expires_at_ms` fails
/// closed.
#[test]
fn m137_a2_expired_manifest_is_refused() {
    let (store, inputs) = inputs();
    let key = manifest_key(store.as_ref()).unwrap_or_else(|_err| std::process::exit(1));
    let manifest = inputs.manifest.clone();
    assert!(verify_manifest(&manifest, &key, 1_000_000 + 3_599_000).is_ok());
    let refused = verify_manifest(&manifest, &key, 1_000_000 + 3_600_001);
    assert!(
        refused.is_err(),
        "A2: prompts expire — a manifest past its expiry is refused"
    );
}

/// A2/T2 — a tampered manifest (any field flipped) is refused: unknown
/// uploads cannot masquerade as prompted ones.
#[test]
fn m137_a2_tampered_manifest_is_refused() {
    let (store, inputs) = inputs();
    let key = manifest_key(store.as_ref()).unwrap_or_else(|_err| std::process::exit(1));
    let mut tampered = inputs.manifest.clone();
    tampered.release_id = 43;
    assert!(
        verify_manifest(&tampered, &key, 1_100_000).is_err(),
        "T2: ingestion rejects uploads whose manifest does not match"
    );
    let mut foreign = inputs.manifest.clone();
    foreign.signature = "0".repeat(64);
    assert!(verify_manifest(&foreign, &key, 1_100_000).is_err());
}

/// A2/T2 — a manifest cannot be replayed: the first ingestion records the
/// use, the second is refused (exactly-once, INV-14).
#[test]
fn m137_a2_manifest_cannot_be_replayed() {
    let (store, inputs) = inputs();
    let key = manifest_key(store.as_ref()).unwrap_or_else(|_err| std::process::exit(1));
    let manifest = inputs.manifest.clone();
    assert!(verify_manifest(&manifest, &key, 1_100_000).is_ok());
    assert!(
        record_manifest_use(store.as_ref(), &manifest, 1_100_000).is_ok(),
        "the first ingestion accepts the prompted upload"
    );
    let replay = record_manifest_use(store.as_ref(), &manifest, 1_200_000);
    assert!(
        replay.is_err(),
        "A2: prompts cannot be replayed — the second use is refused"
    );
}

/// T3 — the output carries the toast contract: scope, expiry and the
/// 120 s auto-clear; the credential is concealed unless revealed.
#[test]
fn m137_t3_output_carries_scope_expiry_and_clear_after() {
    let (_store, inputs) = inputs();
    let output = render_prompt(Shell, &inputs);
    assert_eq!(clear_after_ms(), 120_000, "T3: auto-clear after 120 s");
    assert!(
        output.scope_summary.contains("elcoosp/agent-drops"),
        "the scope summary names the drop repo"
    );
    assert_eq!(output.expires_at_ms, inputs.manifest.expires_at_ms);
    // Concealed by default: the secret is masked; `reveal` shows it.
    let concealed = output.concealed();
    assert!(!concealed.contains(&inputs.token_secret));
    assert!(concealed.contains(&inputs.token_id), "the id stays usable");
    let revealed = output.revealed();
    assert!(revealed.contains(&inputs.token_secret));
}

/// T4 — one snapshot per template (the template contract is pinned text).
#[test]
fn m137_t4_snapshot_shell_template() {
    let output = render_prompt(Shell, &fixed_inputs(None));
    insta::assert_snapshot!("shell_template", output.prompt);
}

/// T4 — the python template snapshot.
#[test]
fn m137_t4_snapshot_python_template() {
    let output = render_prompt(Python, &fixed_inputs(None));
    insta::assert_snapshot!("python_template", output.prompt);
}

/// T4 — the no-network template snapshot.
#[test]
fn m137_t4_snapshot_nonetwork_template() {
    let output = render_prompt(
        NoNetwork,
        &fixed_inputs(Some(PathBuf::from("~/Downloads/agent-drops"))),
    );
    insta::assert_snapshot!("nonetwork_template", output.prompt);
}
