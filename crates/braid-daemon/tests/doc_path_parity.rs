//! M9 A3 — "README and PRIVACY paths match reality (doc test greps socket
//! path from code)." (`docs/milestones/M9.md`, Acceptance criteria)
//!
//! The socket path is derived from the code (`BraidConfig`'s default
//! `socket_path`, i.e. `default_run_dir().join("braid.sock")`); both shipped
//! documents must reference the same path so the zero-egress claim stays
//! verifiable against the implementation.

use braid_model::BraidConfig;

/// The documented macOS tail of the default socket path, e.g.
/// `~/Library/Application Support/ContextBraid/run/braid.sock`.
const DOCS_SOCKET_TAIL: &str = "ContextBraid/run/braid.sock";

fn repo_root() -> anyhow::Result<std::path::PathBuf> {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .map(std::path::Path::to_path_buf)
        .ok_or_else(|| anyhow::anyhow!("crate lives two levels below the repo root"))
}

fn read_doc(name: &str) -> anyhow::Result<String> {
    let path = repo_root()?.join(name);
    std::fs::read_to_string(&path)
        .map_err(|e| anyhow::anyhow!("{name} must be readable at {}: {e}", path.display()))
}

/// The code's default socket path ends with the documented tail (the `run/`
/// private run directory, H-003).
#[test]
fn code_default_socket_path_matches_documented_tail() {
    let socket = BraidConfig::default().daemon.socket_path;
    assert!(
        socket.ends_with(DOCS_SOCKET_TAIL),
        "default socket path {socket:?} must end with {DOCS_SOCKET_TAIL:?}"
    );
}

/// README documents the same socket path the code binds.
#[test]
fn readme_documents_the_real_socket_path() -> anyhow::Result<()> {
    let readme = read_doc("README.md")?;
    assert!(
        readme.contains(DOCS_SOCKET_TAIL),
        "README.md must reference {DOCS_SOCKET_TAIL:?} (M9 A3: docs match reality)"
    );
    Ok(())
}

/// PRIVACY.md documents the same socket path the code binds.
#[test]
fn privacy_documents_the_real_socket_path() -> anyhow::Result<()> {
    let privacy = read_doc("PRIVACY.md")?;
    assert!(
        privacy.contains(DOCS_SOCKET_TAIL),
        "PRIVACY.md must reference {DOCS_SOCKET_TAIL:?} (M9 A3: docs match reality)"
    );
    Ok(())
}
