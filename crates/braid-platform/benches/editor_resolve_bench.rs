//! M59 bench (`docs/milestones/M59.md`): the editor-resolution hot path —
//! `resolve_editor_spec` runs on every focus decision and
//! `resolve_editor_choice` on every `config.set`/`repo.open`, so the
//! lookup must stay flat as the registry grows (INV-16: budgets are code).
//! Runs with `cargo test -p braid-platform --bench editor_resolve_bench`.

use braid_model::CustomEditor;
use braid_platform::editor::{is_known_editor, resolve_editor_choice, resolve_editor_spec};
use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;

fn bench_editor_resolution(c: &mut Criterion) {
    let custom = CustomEditor {
        id: "mycode".to_string(),
        label: "My Code".to_string(),
        command: vec!["/opt/bin/mycode".to_string(), "{path}".to_string()],
    };
    c.bench_function("resolve_editor_spec/registry-aliases", |b| {
        b.iter(|| {
            for favorite in [
                "zed",
                "cursor",
                "vscode",
                "emacs",
                "intellij-idea",
                "unknown",
            ] {
                black_box(resolve_editor_spec(black_box(favorite)));
            }
        });
    });
    c.bench_function("resolve_editor_choice/registry+custom", |b| {
        b.iter(|| {
            for favorite in ["zed", "vscode-insiders", "mycode", "unknown"] {
                black_box(
                    resolve_editor_choice(
                        black_box(favorite),
                        black_box(std::slice::from_ref(&custom)),
                    )
                    .is_ok(),
                );
            }
        });
    });
    c.bench_function("is_known_editor/validation", |b| {
        b.iter(|| {
            for favorite in ["zed", "helix", "nova", "not-an-editor", ""] {
                black_box(is_known_editor(black_box(favorite)));
            }
        });
    });
}

criterion_group!(benches, bench_editor_resolution);
criterion_main!(benches);
