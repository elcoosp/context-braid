//! M60 (`docs/milestones/M60.md`): timing benches for the permission
//! manager and the privilege-ordered window discovery engine (INV-16:
//! budgets are code). The permission manager refresh runs on every app
//! activation re-check, and discovery runs on cockpit refreshes, so both
//! must stay cheap over the fake platform.

use braid_platform::permissions::{PermissionKind, PermissionManager, PermissionState};
use braid_platform::window_discovery::{CgWindow, WindowDiscovery};
use braid_platform::{Clock, FakePlatform, PermissionProbe};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// One temp repos root shared by the discovery benches; each repo gets a
/// `.git` marker like the real discovery engine expects. Exits non-zero on
/// fixture failure (the M27 bench convention: no `expect` in benches).
struct ReposRoot {
    _dir: tempfile::TempDir,
    path: PathBuf,
    names: Vec<String>,
}

fn repos_root(count: usize) -> ReposRoot {
    let dir = tempfile::TempDir::new().unwrap_or_else(|_err| std::process::exit(1));
    let mut names = Vec::new();
    for i in 0..count {
        let name = format!("repo-{i}");
        std::fs::create_dir_all(dir.path().join(&name).join(".git"))
            .unwrap_or_else(|_err| std::process::exit(1));
        names.push(name);
    }
    ReposRoot {
        path: dir.path().to_path_buf(),
        _dir: dir,
        names,
    }
}

/// A discovery engine over the fake platform with `count` repos scripted
/// across the CG window list.
fn scripted_engine(count: usize) -> (FakePlatform, WindowDiscovery, ReposRoot) {
    let repos = repos_root(count);
    let fake = FakePlatform::new();
    fake.processes.set_pids("com.microsoft.VSCode", vec![42]);
    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Granted);
    fake.permissions
        .set_state(PermissionKind::ScreenRecording, PermissionState::Granted);
    let windows: Vec<CgWindow> = repos
        .names
        .iter()
        .map(|name| CgWindow {
            pid: 42,
            owner: "code".into(),
            title: format!("{name} — Visual Studio Code"),
            on_screen: true,
        })
        .collect();
    fake.windows.set_all_windows(windows);
    let engine = WindowDiscovery::with_ax_timeout(&fake.handles(), Duration::from_millis(250));
    (fake, engine, repos)
}

fn bench_permission_refresh(c: &mut Criterion) {
    let fake = FakePlatform::new();
    let manager = PermissionManager::new(
        Arc::clone(&fake.permissions) as Arc<dyn PermissionProbe>,
        Arc::clone(&fake.clock) as Arc<dyn Clock>,
    );
    c.bench_function("permission_manager/refresh", |b| {
        b.iter(|| {
            black_box(manager.refresh());
        });
    });

    // The UIs read the cached snapshot on every render; the read must be
    // lock-cheap and never re-probe (M60 T1).
    let _ = manager.refresh();
    c.bench_function("permission_manager/snapshot-read", |b| {
        b.iter(|| {
            black_box(manager.snapshot());
        });
    });
}

fn bench_window_discovery(c: &mut Criterion) {
    let (fake, engine, repos) = scripted_engine(8);
    c.bench_function("window_discovery/8-repos-cg-source", |b| {
        b.iter(|| {
            black_box(engine.discover(black_box(&repos.path), black_box("vscode")));
        });
    });
    drop(fake);

    // The reduced-mode path (M60 A1) skips probes honestly; the skip-list
    // assembly must not cost more than the happy path.
    let (fake, engine, repos) = scripted_engine(8);
    fake.permissions
        .set_state(PermissionKind::Accessibility, PermissionState::Denied);
    fake.permissions
        .set_state(PermissionKind::ScreenRecording, PermissionState::Denied);
    c.bench_function("window_discovery/reduced-mode-skips", |b| {
        b.iter(|| {
            black_box(engine.discover(black_box(&repos.path), black_box("vscode")));
        });
    });
}

criterion_group!(
    permission_discovery_benches,
    bench_permission_refresh,
    bench_window_discovery
);
criterion_main!(permission_discovery_benches);
