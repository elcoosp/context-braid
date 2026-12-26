//! The M152 notes criterion bench (`docs/milestones/M152.md`): the A1
//! read/write budgets — a save+search cycle stays sub-millisecond at the
//! CLI scale, so the notes surface never shows up in the IPC budget.

use braid_store::InMemoryStore;
use braid_store::notes::{NoteService, SaveNoteRequest};
use criterion::{Criterion, criterion_group, criterion_main};
use std::sync::{Arc, Mutex};

fn save_cycle(service: &NoteService, n: usize) {
    service
        .save(&SaveNoteRequest {
            id: None,
            session_id: Some("bench-session".to_string()),
            repo: None,
            body: format!("bench note {n} about the retry loop and abc123{n:x}0"),
            now_ms: n as u64 + 1,
        })
        .expect("bench save");
}

fn bench_save_and_search(c: &mut Criterion) {
    let service = NoteService::new(Arc::new(Mutex::new(Box::new(InMemoryStore::new()))));
    c.bench_function("notes_save_cycle", |b| {
        b.iter_batched(
            || 0_usize,
            |n| save_cycle(&service, n),
            criterion::BatchSize::SmallInput,
        );
    });
    let search = &service;
    c.bench_function("notes_search_page", |b| {
        b.iter(|| search.search("retry loop", 50).expect("bench search"));
    });
}

criterion_group!(benches, bench_save_and_search);
criterion_main!(benches);
