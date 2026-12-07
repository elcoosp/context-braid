//! M64 bench (`docs/milestones/M64.md`): the terminal-editor detection hot
//! path — `editor_id_for` runs on every process-sweep sample (M53's
//! adaptive 500 ms–5 s poll) and `host_terminal_for` walks the ppid chain
//! per hit, so both must stay flat as the registry grows (INV-16).
//! Runs with `cargo test -p braid-daemon --bench terminal_editors_bench`.

use braid_daemon::terminal_editors::{detect_terminal_editors, editor_id_for, host_terminal_for};
use braid_platform::ProcessSample;
use criterion::{Criterion, criterion_group, criterion_main};
use std::collections::HashMap;
use std::hint::black_box;
use std::path::PathBuf;

fn sweep_sample(proc_id: u32, parent_id: u32, exe: &str, tty: Option<&str>) -> ProcessSample {
    ProcessSample {
        pid: proc_id,
        ppid: parent_id,
        uid: 501,
        exe_path: Some(PathBuf::from(format!("/usr/local/bin/{exe}"))),
        args: Vec::new(),
        cwd: Some(PathBuf::from("/repos/demo")),
        tty: tty.map(std::string::ToString::to_string),
    }
}

fn bench_editor_matching(c: &mut Criterion) {
    // A realistic 500-process sweep with the terminal editors among it.
    let mut samples = Vec::new();
    for pid in 0..500u32 {
        let exe = match pid % 50 {
            0 => "nvim",
            1 => "hx",
            2 => "vim",
            3 => "emacs",
            4 => "vi",
            _ => "zsh",
        };
        samples.push(sweep_sample(
            pid + 1000,
            1 + pid % 16,
            exe,
            Some("/dev/ttys001"),
        ));
    }
    c.bench_function("editor_id_for/500-samples", |b| {
        b.iter(|| {
            for sample in black_box(&samples) {
                black_box(editor_id_for(sample));
            }
        });
    });
    let by_pid: HashMap<u32, &ProcessSample> =
        samples.iter().map(|sample| (sample.pid, sample)).collect();
    c.bench_function("host_terminal_for/ppid-walk", |b| {
        b.iter(|| {
            for sample in black_box(&samples) {
                black_box(host_terminal_for(sample, black_box(&by_pid)));
            }
        });
    });
    c.bench_function("detect_terminal_editors/full-sweep", |b| {
        b.iter(|| {
            black_box(detect_terminal_editors(black_box(&samples), 501, &|_cwd| {
                None
            }))
        });
    });
}

criterion_group!(terminal_editors_group, bench_editor_matching);
criterion_main!(terminal_editors_group);
