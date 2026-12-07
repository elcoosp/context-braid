//! M57 scripted-fake contract tests for the executed focus flow
//! (`docs/milestones/M57.md` A1/A2) — the full query → parse → act
//! pipeline against the deterministic fake platform.

#![cfg(test)]

mod focus_session_tests {
    use braid_platform::fake::FakeAppActivator;
    use braid_platform::terminal::{FocusDriver, FocusNote, TerminalTarget, focus_session};

    /// M57 A1 (`docs/milestones/M57.md`): "For Terminal.app, iTerm2, kitty
    /// and `WezTerm`, focusing a session raises the correct tab/pane in e2e
    /// tests (real apps on a macOS runner or scripted fakes)." The scripted
    /// fake runs the full query → parse → act pipeline.
    #[test]
    fn m57_a1_query_drivers_raise_the_resolved_session_through_the_fake() {
        let fake = FakeAppActivator::default();
        fake.push_terminal_query_output(Ok(
            r#"[{"pane_id": 5, "tty_name": "/dev/ttys002"}]"#.to_string()
        ));
        let report = focus_session(
            &fake,
            "wezterm",
            &TerminalTarget::Tty("/dev/ttys002".to_string()),
        )
        .expect("wezterm raises the pane");
        assert_eq!(report.driver, FocusDriver::Cli);
        assert!(report.session_targeted);
        assert_eq!(report.selector.as_deref(), Some("5"));
        assert_eq!(
            fake.captured_terminal_queries(),
            vec![vec![
                "wezterm".to_string(),
                "cli".to_string(),
                "list".to_string(),
                "--format".to_string(),
                "json".to_string(),
            ]],
        );
        assert_eq!(
            fake.focused_terminal_sessions(),
            vec![vec![
                "wezterm".to_string(),
                "cli".to_string(),
                "activate-pane".to_string(),
                "--pane-id".to_string(),
                "5".to_string(),
            ]],
        );
    }

    /// M57 A1 (scripted fake): kitty's remote-control path maps the tty to
    /// a window id and raises it.
    #[test]
    fn m57_a1_kitty_remote_control_raises_the_window() {
        let fake = FakeAppActivator::default();
        fake.push_terminal_query_output(Ok(
            r#"{"tabs":[{"id":1,"windows":[{"id":31,"foreground_processes":[{"pid":9,"tty":"/dev/ttys007"}]}]}]}"#
                .to_string(),
        ));
        let report = focus_session(
            &fake,
            "kitty",
            &TerminalTarget::Tty("/dev/ttys007".to_string()),
        )
        .expect("kitty raises the window");
        assert!(report.session_targeted);
        assert_eq!(report.selector.as_deref(), Some("31"));
        assert_eq!(
            fake.focused_terminal_sessions(),
            vec![vec![
                "kitty".to_string(),
                "@".to_string(),
                "focus-window".to_string(),
                "--match".to_string(),
                "id:31".to_string(),
            ]],
        );
    }

    /// M57 A1 (scripted fake): `AppleScript` drivers skip the query phase and
    /// embed the sanitized tty directly.
    #[test]
    fn m57_a1_applescript_drivers_raise_the_tab_without_a_query() {
        let fake = FakeAppActivator::default();
        let report = focus_session(
            &fake,
            "terminal-app",
            &TerminalTarget::Tty("/dev/ttys003".to_string()),
        )
        .expect("Terminal.app raises the tab");
        assert!(report.session_targeted);
        assert_eq!(report.selector, None);
        assert_eq!(fake.captured_terminal_queries(), Vec::<Vec<String>>::new());
        let raised = &fake.focused_terminal_sessions()[0];
        assert_eq!(raised[0], "osascript");
        assert!(raised[2].contains("/dev/ttys003"));
    }

    /// M57 A2: when the query finds nothing (tool answered, no hosting
    /// window), the flow degrades to an honest app activation instead of
    /// pretending the session moved (INV-15).
    #[test]
    fn m57_a2_query_miss_degrades_to_app_activation() {
        let fake = FakeAppActivator::default();
        fake.push_terminal_query_output(Ok(
            "[{\"pane_id\": 5, \"tty_name\": \"/dev/ttys001\"}]".to_string()
        ));
        let report = focus_session(
            &fake,
            "wezterm",
            &TerminalTarget::Tty("/dev/ttys999".to_string()),
        )
        .expect("the miss degrades instead of failing");
        assert!(!report.session_targeted);
        assert_eq!(report.note, FocusNote::AppFallback);
        assert_eq!(
            fake.focused_terminal_sessions(),
            vec![vec![
                "open".to_string(),
                "-a".to_string(),
                "com.github.wez.wezterm".to_string(),
            ]],
        );
    }

    /// M57 A2 (continued): a tool that cannot even be spawned degrades the
    /// same way; for a multiplexer without a fallback surface the miss is
    /// surfaced as an error, never a silent no-op.
    #[test]
    fn m57_a2_query_failure_degrades_and_multiplexers_surface_the_miss() {
        let fake = FakeAppActivator::default();
        fake.push_terminal_query_output(Err("kitty @: no socket".to_string()));
        let report = focus_session(
            &fake,
            "kitty",
            &TerminalTarget::Tty("/dev/ttys007".to_string()),
        )
        .expect("kitty degrades to app activation");
        assert!(!report.session_targeted);

        let mux = FakeAppActivator::default();
        mux.push_terminal_query_output(Err("tmux: no server".to_string()));
        assert!(
            focus_session(&mux, "tmux", &TerminalTarget::Tty("/dev/pts/1".to_string())).is_err(),
            "tmux has no app fallback — the miss surfaces"
        );
    }

    /// INV-11 end to end: a hostile tty never reaches the driver — the
    /// focus fails before any spawn happens.
    #[test]
    fn inv11_hostile_tty_never_reaches_the_driver() {
        let fake = FakeAppActivator::default();
        assert!(
            focus_session(
                &fake,
                "terminal-app",
                &TerminalTarget::Tty("/dev/ttys001; rm -rf ~".to_string()),
            )
            .is_err(),
        );
        assert_eq!(fake.focused_terminal_sessions(), Vec::<Vec<String>>::new());
        assert_eq!(fake.captured_terminal_queries(), Vec::<Vec<String>>::new());
    }

    /// M57 A1: unsupported (title-ax) terminals fall back to app
    /// activation with a degraded report, exactly like the flow tests pin.
    #[test]
    fn m57_a2_title_ax_drivers_degrade_to_app_activation() {
        let fake = FakeAppActivator::default();
        let report = focus_session(
            &fake,
            "ghostty",
            &TerminalTarget::Tty("/dev/ttys004".to_string()),
        )
        .expect("ghostty degrades gracefully");
        assert!(!report.session_targeted);
        assert_eq!(
            fake.focused_terminal_sessions(),
            vec![vec![
                "open".to_string(),
                "-a".to_string(),
                "com.mitchellh.ghostty".to_string(),
            ]],
        );
    }
}
