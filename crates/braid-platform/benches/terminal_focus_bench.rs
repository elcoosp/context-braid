//! M57 bench (`docs/milestones/M57.md`): the terminal-focus hot path —
//! `resolve_terminal` runs on every `terminal.focus`/`repo.open`
//! (target=terminal), `focus_flow` builds the driver plan per request and
//! the tmux/tty mapping parses `list-panes` output per focus, so all three
//! must stay flat as the registry grows (INV-16: budgets are code).
//! Runs with `cargo test -p braid-platform --bench terminal_focus_bench`.

use braid_platform::terminal::{
    TerminalTarget, act_argv, capability_matrix, focus_flow, resolve_terminal,
};
use braid_platform::terminal_session::parse_tmux_panes;
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn bench_terminal_resolution(c: &mut Criterion) {
    c.bench_function("resolve_terminal/registry-ids", |b| {
        b.iter(|| {
            for id in [
                "terminal-app",
                "iterm2",
                "kitty",
                "wezterm",
                "ghostty",
                "tmux",
                "nope",
            ] {
                black_box(resolve_terminal(black_box(id)).is_ok());
            }
        });
    });
}

fn bench_focus_flow_build(c: &mut Criterion) {
    let tty = || TerminalTarget::Tty("/dev/ttys007".to_string());
    c.bench_function("focus_flow/all-emulator-drivers", |b| {
        b.iter(|| {
            for id in [
                "terminal-app",
                "iterm2",
                "kitty",
                "wezterm",
                "ghostty",
                "alacritty",
                "warp",
            ] {
                let entry = resolve_terminal(id)
                    .unwrap_or_else(|_| &braid_platform::platform_registry::TERMINALS[0]);
                black_box(focus_flow(entry, &tty()).is_ok());
            }
        });
    });
}

fn bench_tmux_pane_mapping(c: &mut Criterion) {
    // A realistic `tmux list-panes -a` payload (32 panes, one match).
    let mut output = String::new();
    for pane in 0..32u32 {
        let tty = if pane == 17 {
            "/dev/pts/7"
        } else {
            "/dev/pts/1"
        };
        output.push_str(tty);
        output.push('\t');
        output.push_str("session");
        output.push_str(&(pane % 4).to_string());
        output.push('\t');
        output.push_str(&(pane % 6).to_string());
        output.push_str("\t0\t%");
        output.push_str(&(pane + 1).to_string());
        output.push('\n');
    }
    c.bench_function("parse_tmux_panes/32-panes", |b| {
        b.iter(|| {
            black_box(parse_tmux_panes(
                black_box(&output),
                black_box("/dev/pts/7"),
            ))
        });
    });
    c.bench_function("act_argv/substitution", |b| {
        let template = vec![
            "tmux".to_string(),
            "switch-client".to_string(),
            "-t".to_string(),
            "{selector}".to_string(),
        ];
        b.iter(|| black_box(act_argv(black_box(&template), black_box("%17"))));
    });
    c.bench_function("capability_matrix/full", |b| {
        b.iter(|| black_box(capability_matrix()));
    });
}

criterion_group!(
    terminal_focus_group,
    bench_terminal_resolution,
    bench_focus_flow_build,
    bench_tmux_pane_mapping,
);
criterion_main!(terminal_focus_group);
