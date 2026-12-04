//! Persistence benchmark (M12 A3, `docs/milestones/M12.md`): pins the cost
//! of the batched write path and the event read path. "Writes are batched;
//! steady-state disk writes < 1 per minute when idle" — the daemon never
//! writes on a timer (M13 wires the retention job), and `write_batch`
//! commits N operations in a single transaction. Runs with
//! `cargo test -p braid-store --bench store_bench`.

use braid_store::{BraidStore, SqliteStore, WriteOp};
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn percentile(mut samples: Vec<Duration>, permille: usize) -> Duration {
    samples.sort();
    let index = (samples.len() * permille)
        .div_ceil(1_000)
        .saturating_sub(1)
        .min(samples.len() - 1);
    samples[index]
}

fn main() -> anyhow::Result<()> {
    const BATCHES: usize = 100;
    const OPS_PER_BATCH: usize = 100;
    const EVENTS: usize = 5_000;
    let dir = TempDir::new()?;
    let (store, notice) = SqliteStore::open(&dir.path().join("bench.db"))?;
    assert_eq!(notice, braid_store::RecoveryNotice::Clean);

    // Batched writes: 100 ops per batch, 100 batches.
    let mut batch_samples = Vec::with_capacity(BATCHES);
    for b in 0..BATCHES {
        let ops: Vec<WriteOp> = (0..OPS_PER_BATCH)
            .map(|i| WriteOp::SetSetting {
                key: format!("bench-{b}-{i}"),
                value: "v".to_string(),
            })
            .collect();
        let started = Instant::now();
        let applied = store.write_batch(&ops)?;
        batch_samples.push(started.elapsed());
        assert_eq!(applied, OPS_PER_BATCH);
    }
    let batch_p50 = percentile(batch_samples.clone(), 500);
    let batch_p99 = percentile(batch_samples, 990);
    println!(
        "write_batch({OPS_PER_BATCH} ops) × {BATCHES}: p50 = {batch_p50:?}, p99 = {batch_p99:?} (one transaction per batch, M12 A3)"
    );

    // Event ingest and tail read.
    let started = Instant::now();
    for i in 0..EVENTS {
        store.record_event("notification", &format!("bench-{i}"), u64::try_from(i)?)?;
    }
    let ingest = started.elapsed();
    let reads = 2_000_usize;
    let mut read_samples = Vec::with_capacity(reads);
    for _ in 0..reads {
        let started = Instant::now();
        std::hint::black_box(store.recent_events(50)?);
        read_samples.push(started.elapsed());
    }
    let read_p50 = percentile(read_samples.clone(), 500);
    let read_p99 = percentile(read_samples, 990);
    println!(
        "record_event × {EVENTS}: {ingest:?} total ({:?}/event); recent_events(50) × {reads}: p50 = {read_p50:?}, p99 = {read_p99:?}",
        ingest / u32::try_from(EVENTS)?
    );
    println!("done");
    Ok(())
}
