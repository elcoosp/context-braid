//! Terminal-based editors detection (M64, `docs/milestones/M64.md`):
//! Neovim, Helix, Vim and `emacs -nw` are detected through the M53 process
//! sweep — by registry `exe_names` and cwd, independent of which terminal
//! hosts them — and mapped to their hosting terminal so the M57 focus
//! drivers can raise the exact pane (A1: "Neovim in iTerm2, Terminal.app,
//! kitty and Ghostty appears as an editor session and can be focused").
//!
//! Design points the milestone pins:
//! - **T2 registry-driven (A2)**: the editor identities (`nvim`/`hx`/
//!   `vim`/`vi`/`emacs`) and the host-terminal exe names all come from
//!   `registry/terminals.yaml` via `platform_registry::TERMINALS` — there
//!   is no Neovim- or Ghostty-specific match arm anywhere.
//! - **T1 host mapping**: the editor's hosting terminal is resolved by
//!   walking the ppid chain to the first process whose executable matches
//!   a registry emulator/multiplexer; its tty doubles as the M57 focus
//!   address (the pane hosting the editor).
//! - **INV-13**: the known-editor map self-prunes to the live set every
//!   sweep and carries a defensive cap, mirroring [`crate::agents`].
//! - **M53 A2 privacy**: process argv is matched transiently (only for the
//!   `emacs -nw` check) and never persisted — the hit carries pid, tty,
//!   cwd and repo only.

use crate::state::DaemonState;
use crate::sync;
use braid_model::TabContextPayload;
use braid_platform::ProcessSample;
use braid_platform::platform_registry::TERMINALS;
use std::path::PathBuf;

/// Defensive cap on the known-terminal-editor map (INV-13); the map also
/// self-prunes to the live set on every sweep.
pub const TERMINAL_EDITOR_MAX_KNOWN: usize = 1_024;

/// The stable tab-id namespace for terminal-editor sessions (never collides
/// with ASP session hashes — see [`crate::asp::stable_tab_id`]).
fn terminal_editor_tab_id(pid: u32) -> i64 {
    const OFFSET: i64 = 1_000_000_000;
    OFFSET + i64::from(pid)
}

/// One detected terminal editor (M64 T1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalEditorHit {
    /// Process id of the editor.
    pub pid: u32,
    /// Registry id of the editor (`neovim`, `helix`, `vim`, `emacs`).
    pub editor_id: &'static str,
    /// Controlling tty of the editor process — the M57 focus address.
    pub tty: Option<String>,
    /// The editor's working directory.
    pub cwd: Option<PathBuf>,
    /// Git repository root containing `cwd`, when resolvable.
    pub repo: Option<PathBuf>,
    /// Registry id of the hosting terminal (T1: "map to the hosting
    /// terminal window via M57 drivers"), when the ppid walk finds one.
    pub host_terminal_id: Option<&'static str>,
}

/// The registry editor id for an editor process sample (`None` when the
/// process is not a terminal editor). `emacs` only matches a terminal
/// emacs — the transient argv must carry `-nw` (T1; argv is never
/// persisted, M53 A2).
#[must_use]
pub fn editor_id_for(sample: &ProcessSample) -> Option<&'static str> {
    let name = sample.exe_name()?;
    for terminal in TERMINALS {
        if terminal.kind != "editor" {
            continue;
        }
        if terminal
            .exe_names
            .iter()
            .any(|known| known.eq_ignore_ascii_case(&name))
        {
            if terminal.id == "emacs" && !sample.args.iter().any(|arg| arg == "-nw") {
                return None;
            }
            return Some(terminal.id);
        }
    }
    None
}

/// The registry id of the terminal hosting the editor: walks the ppid chain
/// through `by_pid` and returns the first ancestor whose executable matches
/// a registry emulator/multiplexer `exe_names` entry (A2: no hard-coded
/// terminal assumption — Ghostty is one registry entry among many).
#[must_use]
pub fn host_terminal_for<S: std::hash::BuildHasher>(
    sample: &ProcessSample,
    by_pid: &std::collections::HashMap<u32, &ProcessSample, S>,
) -> Option<&'static str> {
    let mut current = sample.ppid;
    for _ in 0..16 {
        let parent = by_pid.get(&current)?;
        let name = parent.exe_name()?;
        for terminal in TERMINALS {
            if terminal.kind != "emulator" && terminal.kind != "multiplexer" {
                continue;
            }
            if terminal
                .exe_names
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&name))
            {
                return Some(terminal.id);
            }
        }
        current = parent.ppid;
    }
    None
}

/// One detection pass over the M53 sweep (pure, deterministic): matches the
/// registry editor identities among the current user's processes, resolves
/// cwd → repo through `repo_resolver` and the hosting terminal through the
/// ppid walk. `known` carries the previously seen pids — the returned hits
/// are the LIVE set, so callers diff started/stopped and callers re-book
/// the dashboard tabs through [`book_terminal_editors`].
pub fn detect_terminal_editors(
    samples: &[ProcessSample],
    self_uid: u32,
    repo_resolver: &dyn Fn(&std::path::Path) -> Option<PathBuf>,
) -> Vec<TerminalEditorHit> {
    let by_pid: std::collections::HashMap<u32, &ProcessSample> =
        samples.iter().map(|sample| (sample.pid, sample)).collect();
    let mut hits = Vec::new();
    for sample in samples {
        if sample.uid != self_uid {
            continue;
        }
        let Some(editor_id) = editor_id_for(sample) else {
            continue;
        };
        let repo = sample.cwd.as_deref().and_then(repo_resolver);
        hits.push(TerminalEditorHit {
            pid: sample.pid,
            editor_id,
            tty: sample.tty.clone(),
            cwd: sample.cwd.clone(),
            repo,
            host_terminal_id: host_terminal_for(sample, &by_pid),
        });
        if hits.len() >= TERMINAL_EDITOR_MAX_KNOWN {
            break;
        }
    }
    hits
}

/// Synthesizes the dashboard tab for one hit (M64 T1: "appears as an editor
/// session"): the editor registry id is the browser id, the controlling
/// tty rides the payload (M57 `terminal.focus` routes through it), and the
/// repo anchors the tab→repo binding. Display name comes from the registry.
#[must_use]
pub fn editor_tab(hit: &TerminalEditorHit, now_ms: u64) -> TabContextPayload {
    let label = TERMINALS
        .iter()
        .find(|terminal| terminal.id == hit.editor_id)
        .map_or("editor", |terminal| terminal.display_name);
    let repo_name = hit
        .repo
        .as_ref()
        .and_then(|repo| repo.file_name())
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    TabContextPayload {
        browser: hit.editor_id.to_string(),
        window_id: 0,
        tab_id: terminal_editor_tab_id(hit.pid),
        opener_tab_id: None,
        incognito: false,
        url: hit
            .repo
            .as_ref()
            .map_or_else(String::new, |repo| format!("file://{}", repo.display())),
        title: if repo_name.is_empty() {
            label.to_string()
        } else {
            format!("{label} — {repo_name}")
        },
        context_snippet: String::new(),
        status: braid_model::AgentStatus::Idle,
        is_focused: false,
        window_bounds: None,
        updated_at_ms: now_ms,
        adapter_health: None,
        task: None,
        tty: hit.tty.clone(),
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

/// Books the detected terminal editors into the dashboard (M64 T1): the
/// live hits are upserted through the same tab pipeline browser/ASP tabs
/// use (exactly-once, INV-14); pids that left the live set have their tabs
/// closed. Returns the durable store ops for the executor.
pub fn book_terminal_editors(
    st: &mut DaemonState,
    hits: &[TerminalEditorHit],
    now_ms: u64,
) -> Vec<braid_store::WriteOp> {
    let live: std::collections::BTreeSet<i64> = hits
        .iter()
        .map(|hit| terminal_editor_tab_id(hit.pid))
        .collect();
    let known_before: std::collections::BTreeSet<i64> =
        st.terminal_editor_pids.iter().copied().collect();
    let mut tabs = Vec::new();
    for hit in hits {
        tabs.push(editor_tab(hit, now_ms));
    }
    let mut ops = Vec::new();
    if !tabs.is_empty() {
        ops.extend(sync::process_report_tabs(st, tabs));
    }
    // Sessions whose process left the sweep leave the cockpit.
    for stale in known_before.difference(&live).copied().collect::<Vec<_>>() {
        let browser = st
            .terminal_editor_browsers
            .get(&stale)
            .cloned()
            .unwrap_or_else(|| "editor".to_string());
        ops.extend(sync::process_tab_closed(
            st,
            &browser,
            braid_proto::DEFAULT_PROFILE_ID,
            0,
            stale,
        ));
    }
    // INV-13: the known map self-prunes to the live set.
    st.terminal_editor_pids = live;
    st.terminal_editor_browsers = hits
        .iter()
        .map(|hit| (terminal_editor_tab_id(hit.pid), hit.editor_id.to_string()))
        .collect();
    ops
}

#[cfg(test)]
mod tests {
    use super::{
        TerminalEditorHit, book_terminal_editors, detect_terminal_editors, editor_id_for,
        editor_tab, host_terminal_for,
    };
    use braid_platform::fake::FakePlatform;
    use braid_platform::{ProcessSample, fake::FakeProcessTable};
    use std::path::PathBuf;
    use std::sync::Arc;

    fn sample(
        proc_id: u32,
        parent_id: u32,
        exe: &str,
        tty: Option<&str>,
        cwd: Option<&str>,
        args: &[&str],
    ) -> ProcessSample {
        ProcessSample {
            pid: proc_id,
            ppid: parent_id,
            uid: 501,
            exe_path: Some(PathBuf::from(format!("/usr/local/bin/{exe}"))),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
            cwd: cwd.map(std::path::PathBuf::from),
            tty: tty.map(std::string::ToString::to_string),
        }
    }

    fn no_repo(_cwd: &std::path::Path) -> Option<PathBuf> {
        None
    }

    /// M64 T1 (`docs/milestones/M64.md`): "Use the process table to find
    /// nvim/hx/vim/emacs -nw with cwd → repo".
    #[test]
    fn m64_t1_registry_editor_identities_match_the_sweep() {
        let nvim = sample(
            100,
            90,
            "nvim",
            Some("/dev/ttys003"),
            Some("/repos/demo"),
            &[],
        );
        assert_eq!(editor_id_for(&nvim), Some("neovim"));
        let hx = sample(101, 90, "hx", Some("/dev/ttys004"), None, &[]);
        assert_eq!(editor_id_for(&hx), Some("helix"));
        let vim = sample(102, 90, "vim", Some("/dev/pts/2"), None, &[]);
        assert_eq!(editor_id_for(&vim), Some("vim"));
        let vi = sample(103, 90, "vi", Some("/dev/pts/3"), None, &[]);
        assert_eq!(editor_id_for(&vi), Some("vim"), "vi is a vim alias");
        let term_emacs = sample(104, 90, "emacs", None, None, &["-nw"]);
        assert_eq!(editor_id_for(&term_emacs), Some("emacs"));
        let gui_emacs = sample(105, 90, "emacs", None, None, &[]);
        assert_eq!(
            editor_id_for(&gui_emacs),
            None,
            "GUI emacs is not a terminal editor"
        );
        let unrelated = sample(106, 90, "code", None, None, &[]);
        assert_eq!(editor_id_for(&unrelated), None);
    }

    /// M64 A1 (`docs/milestones/M64.md`): "Neovim in iTerm2, Terminal.app,
    /// kitty and Ghostty appears as an editor session and can be focused."
    /// The ppid walk resolves the hosting terminal from registry exe names
    /// for every host, and the synthesized tab carries the tty the M57
    /// drivers focus.
    #[test]
    fn m64_a1_nvim_in_every_terminal_resolves_its_host_and_focus_address() {
        let hosts: [(&str, &str, u32); 4] = [
            ("iTerm2", "iterm2", 90),
            ("Terminal", "terminal-app", 91),
            ("kitty", "kitty", 92),
            ("ghostty", "ghostty", 93),
        ];
        for (exe, expected_id, host_pid) in hosts {
            let mut samples = vec![sample(host_pid, 1, exe, Some("/dev/ttys900"), None, &[])];
            samples.push(sample(
                200,
                host_pid,
                "nvim",
                Some("/dev/ttys901"),
                Some("/repos/demo"),
                &[],
            ));
            let by_pid: std::collections::HashMap<u32, &ProcessSample> =
                samples.iter().map(|sample| (sample.pid, sample)).collect();
            let nvim = &samples[1];
            assert_eq!(host_terminal_for(nvim, &by_pid), Some(expected_id));
            let hits = detect_terminal_editors(&samples, 501, &|cwd| {
                if cwd.starts_with("/repos/demo") {
                    Some(PathBuf::from("/repos/demo"))
                } else {
                    None
                }
            });
            assert_eq!(hits.len(), 1, "{exe} hosts exactly one editor hit");
            let hit = &hits[0];
            assert_eq!(hit.editor_id, "neovim");
            assert_eq!(hit.host_terminal_id, Some(expected_id));
            assert_eq!(hit.tty.as_deref(), Some("/dev/ttys901"));
            let tab = editor_tab(hit, 1);
            assert_eq!(tab.browser, "neovim");
            assert_eq!(tab.tty.as_deref(), Some("/dev/ttys901"));
            assert_eq!(tab.title, "Neovim — demo");
        }
    }

    /// M64 A2 (`docs/milestones/M64.md`): "No Neovim-specific terminal
    /// assumption remains in code." Detection is registry-driven end to
    /// end — the sweep match and the host walk never name an editor or a
    /// terminal; a registry-driven sanity check keeps it that way.
    #[test]
    fn m64_a2_detection_is_registry_driven_end_to_end() {
        // Every registry terminal editor is detectable through the same
        // sweep matcher, whatever terminal hosts it.
        for terminal in braid_platform::platform_registry::TERMINALS {
            if terminal.kind != "editor" {
                continue;
            }
            let exe = terminal.exe_names[0];
            let mut args: Vec<&str> = Vec::new();
            if terminal.id == "emacs" {
                args.push("-nw");
            }
            let sample = sample(300, 1, exe, Some("/dev/pts/9"), None, &args);
            assert_eq!(
                editor_id_for(&sample),
                Some(terminal.id),
                "{} must be detected from its registry exe_names",
                terminal.id
            );
        }
        // The hosting-terminal walk covers every emulator registry entry's
        // exe names — no special case can hide behind a missing name.
        for terminal in braid_platform::platform_registry::TERMINALS {
            if terminal.kind != "emulator" {
                continue;
            }
            let host = sample(
                400,
                1,
                terminal.exe_names[0],
                Some("/dev/ttys900"),
                None,
                &[],
            );
            let editor = sample(401, 400, "nvim", Some("/dev/ttys901"), None, &[]);
            let by_pid = std::collections::HashMap::from([(400u32, &host), (401u32, &editor)]);
            assert_eq!(
                host_terminal_for(&editor, &by_pid),
                Some(terminal.id),
                "{} must resolve as a host terminal",
                terminal.id
            );
        }
    }

    /// M64 T1 focusability: booking a hit through the daemon state surfaces
    /// the editor session in the dashboard payload with its tty attached —
    /// the `terminal.focus` address (M57 drivers raise the pane).
    #[tokio::test]
    async fn m64_t1_booked_editor_sessions_carry_the_focus_address() {
        use crate::commands::apply_focus_decision;
        use crate::state::DaemonState;
        use tokio::sync::broadcast;

        let fake = Arc::new(FakePlatform::new());
        let (tx, _) = broadcast::channel(16);
        let mut st = DaemonState::new(braid_model::BraidConfig::default(), tx, fake.handles());
        let repo = PathBuf::from("/repos/demo");
        let samples = vec![
            sample(90, 1, "kitty", Some("/dev/ttys900"), None, &[]),
            sample(
                200,
                90,
                "nvim",
                Some("/dev/ttys901"),
                Some("/repos/demo"),
                &[],
            ),
        ];
        let resolver = |cwd: &std::path::Path| {
            if cwd.starts_with("/repos/demo") {
                Some(repo.clone())
            } else {
                None
            }
        };
        let hits = detect_terminal_editors(&samples, 501, &resolver);
        assert_eq!(hits.len(), 1);
        book_terminal_editors(&mut st, &hits, 1_000);
        assert!(
            st.terminal_editor_pids
                .contains(&super::terminal_editor_tab_id(200))
        );

        // The booked tab cycles through the focus decision: a tty-backed
        // tab routes to the M57 terminal focus effect (A1 "can be focused").
        let tab = editor_tab(&hits[0], 1_000);
        st.active_repo = Some("demo".to_string());
        let decision = crate::commands::FocusDecision {
            repo: "demo".to_string(),
            cursor: 1,
            tab,
        };
        let effect = apply_focus_decision(&mut st, &decision, "default");
        assert!(
            matches!(effect, crate::actors::effects::Effect::TerminalFocus { .. }),
            "the tty-backed editor session focuses through the M57 drivers"
        );
        if let crate::actors::effects::Effect::TerminalFocus { terminal, tty, .. } = effect {
            assert_eq!(
                terminal, "terminal-app",
                "the configured terminal id rides the effect"
            );
            assert_eq!(tty.as_deref(), Some("/dev/ttys901"));
        }
        // fire-and-forget by contract: nothing to handle (M29 T2 hygiene).
        let _ = FakeProcessTable::default();
    }

    /// M64 T2 (M53 A2 privacy preserved): the hit never persists argv.
    #[test]
    fn m64_privacy_hits_carry_no_argv() {
        let samples = vec![sample(
            210,
            90,
            "nvim",
            Some("/dev/pts/4"),
            None,
            &["--clean"],
        )];
        for hit in detect_terminal_editors(&samples, 501, &no_repo) {
            let tab = editor_tab(&hit, 1);
            assert!(tab.tty.is_some());
            // TerminalEditorHit carries no argv by construction (M53 A2).
            let _: TerminalEditorHit = hit;
        }
    }
}
