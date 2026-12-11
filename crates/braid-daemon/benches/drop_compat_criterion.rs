//! Criterion bench for the Drop compat suite hot path (M157 T3,
//! `docs/milestones/M157.md`): `select_capability` over the matrix (the seam
//! `drop_prompt::render_prompt` consults) and a full `MatrixMethodSelector`
//! decision. Runs with `cargo bench -p braid-daemon --bench drop_compat_criterion`.

use braid_daemon::drop_compat::{
    DropMethodSelector, MatrixMethodSelector, SandboxCapabilityMatrix, select_capability,
};
use braid_daemon::drop_transport::DropSettings;
use criterion::{Criterion, criterion_group, criterion_main};

const PLATFORMS: &[&str] = &[
    "codex-cli",
    "python-only-sandbox",
    "claude-code-web",
    "locked-sandbox",
];

fn bench_compat(c: &mut Criterion) {
    let matrix = SandboxCapabilityMatrix::default_matrix();
    let github = DropSettings::GitHubRelease {
        repo: "acme/drops".into(),
        release_id: 7,
    };
    let selector = MatrixMethodSelector::new();

    c.bench_function("drop/compat_select_capability", |b| {
        b.iter(|| {
            for platform in PLATFORMS {
                let _ = select_capability(&matrix, &github, platform);
            }
        });
    });

    c.bench_function("drop/compat_method_choice", |b| {
        b.iter(|| {
            let _ = selector.select(&matrix, &github, "codex-cli");
        });
    });
}

criterion_group!(benches, bench_compat);
criterion_main!(benches);
