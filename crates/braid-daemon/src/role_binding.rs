//! Role binding: a v2 client's declared role is capped to its process
//! identity when the invoked program is one of the shipped clients (M9 T3 —
//! roles are otherwise self-declared on the wire).

use braid_proto::v2::ClientRole;

/// Binds a v2 client's declared role to its process identity when the
/// executable is one of the shipped clients (M9 T3: roles are otherwise
/// self-declared on the wire). A known binary can never claim a role with
/// more capability than its identity holds; unknown peers (third-party
/// integrations, test harnesses) keep the declared role.
#[must_use]
pub fn bound_role_for_peer(declared: ClientRole, peer_executable: Option<&str>) -> ClientRole {
    let Some(name) = peer_executable
        .and_then(|path| std::path::Path::new(path).file_name())
        .and_then(std::ffi::OsStr::to_str)
    else {
        return declared;
    };
    let expected = if name.contains("braid-host") {
        Some(ClientRole::Extension)
    } else if name.contains("ContextBraid") {
        Some(ClientRole::App)
    } else if name.to_ascii_lowercase().contains("raycast") {
        Some(ClientRole::Raycast)
    } else if name == "braid" || name.starts_with("braid-") {
        Some(ClientRole::Cli)
    } else {
        None
    };
    match expected {
        Some(expected) if role_rank(declared) > role_rank(expected) => expected,
        _ => declared,
    }
}

const fn role_rank(role: ClientRole) -> u8 {
    match role {
        ClientRole::Extension => 0,
        ClientRole::Plugin => 1,
        ClientRole::Raycast => 2,
        ClientRole::Cli => 3,
        ClientRole::App => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::bound_role_for_peer;
    use braid_proto::v2::ClientRole;

    /// The role cap: a known executable never claims more than its identity.
    #[test]
    fn declared_role_is_capped_to_the_peer_program() {
        assert_eq!(
            bound_role_for_peer(ClientRole::Cli, Some("/inst/bin/braid-host")),
            ClientRole::Extension,
            "the native-messaging host is an extension peer"
        );
        assert_eq!(
            bound_role_for_peer(
                ClientRole::App,
                Some("/Applications/ContextBraid.app/Contents/MacOS/ContextBraid")
            ),
            ClientRole::App,
            "the native app keeps its own role"
        );
        assert_eq!(
            bound_role_for_peer(ClientRole::Cli, Some("/opt/homebrew/bin/braid")),
            ClientRole::Cli
        );
        assert_eq!(
            bound_role_for_peer(ClientRole::App, Some("/usr/bin/python3")),
            ClientRole::App,
            "unknown peers keep the declared role"
        );
        assert_eq!(
            bound_role_for_peer(ClientRole::Extension, Some("/inst/bin/braid-host")),
            ClientRole::Extension
        );
    }
}
