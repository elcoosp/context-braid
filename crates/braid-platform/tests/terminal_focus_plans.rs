//! M57 unit coverage for the registry-driven plan builders
//! (`docs/milestones/M57.md`), moved to an integration target to stay under
//! the M1 A3 source budget. Pins the roadmap acceptance criteria verbatim.

#![cfg(test)]

use braid_platform::platform_registry::TERMINALS;
use braid_platform::terminal::{
    FocusDriver, FocusNote, PaneRef, TerminalTarget, act_argv, capability_matrix, fallback_flow,
    focus_flow, open_flow, resolve_terminal, sanitize_tty, sanitize_window_title, terminal_entry,
};
use braid_platform::terminal_session::{
    parse_kitty_window_id, parse_tmux_panes, parse_wezterm_pane_id,
};

mod tests {
    use super::TERMINALS;
    use super::{
        FocusDriver, FocusNote, PaneRef, TerminalTarget, act_argv, capability_matrix,
        fallback_flow, focus_flow, open_flow, parse_kitty_window_id, parse_tmux_panes,
        parse_wezterm_pane_id, resolve_terminal, sanitize_tty, sanitize_window_title,
        terminal_entry,
    };

    fn entry(id: &str) -> &'static braid_platform::platform_registry::TerminalEntry {
        terminal_entry(id).expect("registry terminal exists")
    }

    /// Builds the expected argv for assertions.
    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    /// M57 T1 (`docs/milestones/M57.md`): "Implement drivers where an
    /// automation API exists: Terminal.app and iTerm2 (`AppleScript`/Python
    /// API by tty), kitty (remote control), `WezTerm` (`wezterm cli`),
    /// Ghostty/Alacritty/Warp via window-title + AX best-effort". Every
    /// emulator resolves its driver from the registry and produces the
    /// right plan for a tty target.
    #[test]
    fn m57_t1_every_emulator_produces_its_driver_plan_for_a_tty() {
        // `AppleScript` drivers: direct osascript by tty.
        let terminal_app = focus_flow(
            entry("terminal-app"),
            &TerminalTarget::Tty("/dev/ttys003".into()),
        )
        .expect("Terminal.app focuses by tty");
        assert_eq!(terminal_app.driver, FocusDriver::ApplescriptTty);
        assert!(terminal_app.query.is_none());
        assert!(!terminal_app.degraded);
        assert_eq!(terminal_app.note, FocusNote::SessionTargeted);
        let act_argv_direct = &terminal_app.act_template;
        assert_eq!(act_argv_direct[0], "osascript");
        assert_eq!(act_argv_direct[1], "-e");
        assert!(act_argv_direct[2].contains("tell application \"Terminal\""));
        assert!(act_argv_direct[2].contains("/dev/ttys003"));

        let iterm = focus_flow(entry("iterm2"), &TerminalTarget::Tty("/dev/ttys004".into()))
            .expect("iTerm2 focuses by tty");
        assert!(iterm.act_template[2].contains("tell application \"iTerm2\""));

        // kitty remote control: query then focus-window by id.
        let kitty = focus_flow(entry("kitty"), &TerminalTarget::Tty("/dev/ttys005".into()))
            .expect("kitty focuses via remote control");
        assert_eq!(kitty.driver, FocusDriver::RemoteControl);
        assert_eq!(
            kitty.query.as_deref(),
            Some(argv(&["kitty", "@", "ls"]).as_slice()),
        );
        assert_eq!(
            act_argv(&kitty.act_template, "17"),
            vec!["kitty", "@", "focus-window", "--match", "id:17"],
        );

        // `WezTerm` CLI: query then activate-pane by pane id.
        let wezterm = focus_flow(
            entry("wezterm"),
            &TerminalTarget::Tty("/dev/ttys006".into()),
        )
        .expect("`WezTerm` focuses via cli");
        assert_eq!(
            wezterm.query.as_deref(),
            Some(argv(&["wezterm", "cli", "list", "--format", "json"]).as_slice()),
        );
        assert_eq!(
            act_argv(&wezterm.act_template, "3"),
            vec!["wezterm", "cli", "activate-pane", "--pane-id", "3"],
        );

        // Ghostty/Alacritty/Warp: window-title + AX best effort degrades to
        // app activation (A2) — with a tty there is no title evidence.
        for id in ["ghostty", "alacritty", "warp"] {
            let flow = focus_flow(entry(id), &TerminalTarget::Tty("/dev/ttys007".into()))
                .expect("title-ax drivers degrade instead of failing");
            assert!(flow.degraded, "{id} must report the degradation");
            assert_eq!(flow.note, FocusNote::AppFallback);
            assert_eq!(
                act_argv(&flow.act_template, ""),
                vec!["open", "-a", entry(id).bundle_id.expect("bundle")],
                "{id} falls back to activating its app",
            );
        }
    }

    /// M57 A1 (`docs/milestones/M57.md`): "For Terminal.app, iTerm2, kitty
    /// and `WezTerm`, focusing a session raises the correct tab/pane in e2e
    /// tests (real apps on a macOS runner or scripted fakes)." The scripted
    /// fake contract: every supported (terminal, tty) combination yields a
    /// plan whose act phase is a single spawn and whose query phase is a
    /// single capture — exactly what the fake runner records.
    #[test]
    fn m57_a1_supported_terminals_have_single_spawn_focus_plans() {
        for id in ["terminal-app", "iterm2", "kitty", "wezterm"] {
            let flow = focus_flow(entry(id), &TerminalTarget::Tty("/dev/ttys002".into()))
                .expect("supported terminal");
            assert!(!flow.degraded, "{id} targets the session");
            if flow.query.is_some() {
                assert!(flow.driver.needs_query());
            }
            assert_eq!(
                flow.act_template.first().map(String::as_str),
                Some(match id {
                    "terminal-app" | "iterm2" => "osascript",
                    "kitty" => "kitty",
                    _ => "wezterm",
                })
            );
        }
    }

    /// M57 T2: "tmux/zellij awareness: detect the client tty, list
    /// sessions/panes, select pane via CLI". tmux lists panes across
    /// sessions and selects by the stable pane id; zellij has no external
    /// pane targeting, so the flow is an honest session-only attach.
    #[test]
    fn m57_t2_tmux_targets_panes_and_zellij_degrades_to_session_attach() {
        let tmux = focus_flow(entry("tmux"), &TerminalTarget::Tty("/dev/pts/3".into()))
            .expect("tmux maps the client tty to a pane");
        assert_eq!(tmux.driver, FocusDriver::Cli);
        assert_eq!(
            tmux.query.as_deref(),
            Some(
                argv(&[
                    "tmux",
                    "list-panes",
                    "-a",
                    "-F",
                    "#{pane_tty}\t#{session_name}\t#{window_index}\t#{pane_index}\t#{pane_id}",
                ])
                .as_slice(),
            ),
        );
        assert_eq!(
            act_argv(&tmux.act_template, "%7"),
            vec!["tmux", "switch-client", "-t", "%7"],
        );

        let pane = PaneRef {
            session: "work".into(),
            window_index: 2,
            pane_index: 1,
            pane_id: "%7".into(),
        };
        let direct = focus_flow(entry("tmux"), &TerminalTarget::Pane(pane))
            .expect("a resolved pane is targeted directly");
        assert!(!direct.degraded);
        assert_eq!(
            direct.act_template,
            vec!["tmux", "switch-client", "-t", "%7"],
        );

        let zellij = focus_flow(entry("zellij"), &TerminalTarget::Tty("/dev/pts/4".into()))
            .expect("zellij degrades instead of failing");
        assert!(zellij.degraded);
        assert_eq!(zellij.note, FocusNote::SessionOnly);
        assert_eq!(zellij.act_template, vec!["zellij", "attach"]);
    }

    /// M57 A2: "Unsupported terminals fall back gracefully with a clear
    /// tooltip." The fallback plan is always an app activation and never a
    /// silent success — `degraded` + [`FocusNote::AppFallback`] carry the
    /// honest state (INV-15).
    #[test]
    fn m57_a2_fallback_flow_is_app_activation_with_honest_state() {
        for id in [
            "ghostty",
            "alacritty",
            "warp",
            "kitty",
            "iterm2",
            "terminal-app",
        ] {
            let flow = fallback_flow(entry(id)).expect("app terminals have a fallback");
            assert!(flow.degraded);
            assert_eq!(flow.note, FocusNote::AppFallback);
            assert!(flow.query.is_none());
        }
        assert!(
            fallback_flow(entry("tmux")).is_none(),
            "multiplexers have no app to activate"
        );
    }

    /// M57 T3: "Capability matrix per terminal shown in docs and
    /// settings" — every emulator/multiplexer appears exactly once with its
    /// driver, and session targeting is claimed only where it exists.
    #[test]
    fn m57_t3_capability_matrix_covers_emulators_and_multiplexers() {
        let matrix = capability_matrix();
        let expected = TERMINALS
            .iter()
            .filter(|entry| entry.kind != "editor")
            .count();
        assert_eq!(matrix.len(), expected);
        for row in &matrix {
            assert!(
                row.kind == "emulator" || row.kind == "multiplexer",
                "{} must be an emulator or multiplexer",
                row.id
            );
        }
        let by_id = |id: &str| {
            matrix
                .iter()
                .find(|row| row.id == id)
                .unwrap_or_else(|| panic!("{id} in the matrix"))
        };
        assert_eq!(by_id("terminal-app").driver, "applescript-tty");
        assert!(by_id("terminal-app").session_targeting);
        assert_eq!(by_id("kitty").driver, "remote-control");
        assert!(by_id("kitty").session_targeting);
        assert_eq!(by_id("wezterm").driver, "cli");
        assert_eq!(by_id("ghostty").driver, "title-ax");
        assert!(
            !by_id("ghostty").session_targeting,
            "title-ax terminals degrade to app activation"
        );
        assert_eq!(by_id("tmux").kind, "multiplexer");
        assert!(by_id("tmux").session_targeting);
        assert!(
            !by_id("zellij").session_targeting,
            "zellij is session-attach only"
        );
    }

    /// M57 T4: "User-configurable preferred terminal (replaces the
    /// hard-coded Terminal.app)" — the configured id resolves through the
    /// registry; unknown ids are rejected with the supported list (the
    /// daemon wraps it in `E3003`, never a silent fallback).
    #[test]
    fn m57_t4_configured_terminal_resolves_through_the_registry() {
        assert_eq!(resolve_terminal("ghostty").expect("known").id, "ghostty");
        assert_eq!(resolve_terminal("  Kitty ").expect("trims").id, "kitty");
        let reason = resolve_terminal("not-a-terminal")
            .map(|entry| entry.id)
            .expect_err("unknown rejected");
        assert!(reason.contains("not-a-terminal"));
        assert!(reason.contains("tmux") && reason.contains("terminal-app"));
        assert!(resolve_terminal("  ").is_err(), "empty ids rejected");
        assert!(
            resolve_terminal("neovim").is_err(),
            "terminal editors are not open targets"
        );
    }

    /// M57 T4: opening a repo goes to the configured terminal through its
    /// bundle id — the hard-coded `open -a Terminal` match arm is gone.
    #[test]
    fn m57_t4_open_flow_uses_the_registry_bundle() {
        let flow = open_flow(entry("ghostty"), "/repos/demo").expect("app terminal opens paths");
        assert_eq!(
            flow.act_template,
            vec!["open", "-a", "com.mitchellh.ghostty", "/repos/demo"],
        );
        assert!(
            open_flow(entry("tmux"), "/repos/demo").is_err(),
            "multiplexers do not open paths directly"
        );
    }

    /// INV-11: process metadata is untrusted. Ttys and titles are
    /// validated before they reach an `AppleScript` or match expression.
    #[test]
    fn inv11_ttys_and_titles_are_sanitized() {
        assert_eq!(
            sanitize_tty(" /dev/ttys001 ").expect("plain"),
            "/dev/ttys001"
        );
        for hostile in [
            "dev/ttys001",
            "/dev/ttys001; rm -rf ~",
            "/dev/ttys001\" & do shell script \"x",
            "/dev/pts/$(curl evil)",
            "/dev/very-long-path-that-should-be-rejected-because-it-exceeds-sixty-four-characters",
        ] {
            assert!(sanitize_tty(hostile).is_err(), "{hostile:?} rejected");
        }
        assert_eq!(
            sanitize_window_title(" my repo — zsh ").expect("plain"),
            "my repo — zsh",
        );
        assert!(sanitize_window_title("").is_err());
        assert!(sanitize_window_title("bad\u{7}bell").is_err());
        let long = "x".repeat(201);
        assert!(sanitize_window_title(&long).is_err());
    }

    /// The tty→pane mapping (M57 T2) parses `tmux list-panes -a` output
    /// tab-separated and returns the matching pane.
    #[test]
    fn tmux_pane_parser_maps_the_client_tty() {
        let output = "/dev/pts/1\twork\t0\t0\t%3\n\
                      /dev/pts/2\tscratch\t1\t0\t%5\n\
                      /dev/pts/2\tscratch\t2\t1\t%7\n\
                      garbage without tabs\n";
        let pane = parse_tmux_panes(output, "/dev/pts/2").expect("pane found");
        assert_eq!(
            pane,
            PaneRef {
                session: "scratch".into(),
                window_index: 1,
                pane_index: 0,
                pane_id: "%5".into(),
            },
            "the first pane of the matching tty wins"
        );
        assert!(parse_tmux_panes(output, "/dev/pts/9").is_none());
        assert!(parse_tmux_panes("", "/dev/pts/1").is_none());
    }

    /// kitty remote control (`kitty @ ls`): the window whose foreground
    /// process owns the tty is the focus target.
    #[test]
    fn kitty_ls_parser_maps_the_tty_to_a_window_id() {
        let json = r#"{
            "tabs": [
                { "id": 1, "windows": [
                    { "id": 11, "foreground_processes": [{"pid": 100, "tty": "/dev/ttys001"}] },
                    { "id": 12, "foreground_processes": [{"pid": 200, "tty": "/dev/ttys009"}] }
                ]},
                { "id": 2, "windows": [
                    { "id": 21, "foreground_processes": [{"pid": 300, "tty": "/dev/ttys003"}] }
                ]}
            ]
        }"#;
        assert_eq!(
            parse_kitty_window_id(json, "/dev/ttys003").as_deref(),
            Some("21"),
        );
        assert_eq!(
            parse_kitty_window_id(json, "/dev/ttys009").as_deref(),
            Some("12"),
        );
        assert!(parse_kitty_window_id(json, "/dev/ttys042").is_none());
        assert!(parse_kitty_window_id("not json", "/dev/ttys001").is_none());
    }

    /// `WezTerm` (`wezterm cli list --format json`): the pane owning the tty
    /// is the focus target.
    #[test]
    fn wezterm_list_parser_maps_the_tty_to_a_pane_id() {
        let json = r#"[
            {"pane_id": 0, "tty_name": "/dev/ttys001", "title": "zsh"},
            {"pane_id": 5, "tty_name": "/dev/ttys002", "title": "claude"}
        ]"#;
        assert_eq!(
            parse_wezterm_pane_id(json, "/dev/ttys002").as_deref(),
            Some("5")
        );
        assert!(parse_wezterm_pane_id(json, "/dev/ttys009").is_none());
        assert!(parse_wezterm_pane_id("[]", "/dev/ttys001").is_none());
    }

    /// M35 A3 heritage: terminals never gain hard-coded focus arms — the
    /// registry is the only driver source, and every non-editor entry
    /// carries a valid driver id.
    #[test]
    fn registry_is_the_only_driver_source() {
        for terminal in TERMINALS {
            let driver = terminal
                .focus_driver
                .map_or(FocusDriver::None, FocusDriver::from_registry_id);
            if terminal.kind == "editor" {
                assert_eq!(driver, FocusDriver::None);
            } else {
                assert_ne!(
                    driver,
                    FocusDriver::None,
                    "{} must declare a driver",
                    terminal.id
                );
            }
        }
    }
}
