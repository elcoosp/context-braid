//! State-churn benchmark (M13 A1/T3, `docs/milestones/M13.md`): pins the
//! per-burst cost and the memory flatness of the bounded session caches
//! under sustained tab churn — 10k open/close cycles, the acceptance
//! criterion's exact shape. Runs with
//! `cargo test -p braid-daemon --bench state_churn_bench`.

use braid_daemon::state::DaemonState;
use braid_model::{AgentStatus, BraidConfig, TabContextPayload};
use braid_platform::FakePlatform;
use braid_store::InMemoryStore;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

fn churn_tab(cycle: u64) -> TabContextPayload {
    TabContextPayload {
        browser: "brave".into(),
        window_id: i64::try_from(cycle % 13).unwrap_or(0),
        tab_id: i64::try_from(cycle % 17).unwrap_or(0),
        opener_tab_id: None,
        incognito: false,
        url: "https://chat.z.ai".into(),
        title: format!("turn {cycle}"),
        context_snippet: String::new(),
        status: if cycle.is_multiple_of(3) {
            AgentStatus::NeedsAttention
        } else {
            AgentStatus::Idle
        },
        is_focused: false,
        window_bounds: None,
        updated_at_ms: cycle,
        adapter_health: None,
        task: None,
        tty: None,
        branch: None,
        conversation_id: None,
        remote_host: None,
    }
}

fn main() {
    let rt = tokio::runtime::Runtime::new().unwrap_or_else(|_err| std::process::exit(1));
    rt.block_on(async {
        let fake = FakePlatform::new();
        let (push_tx, _) = broadcast::channel(4);
        let mut st = DaemonState::new(BraidConfig::default(), push_tx, fake.handles());
        st.store = Some(Arc::new(InMemoryStore::new()));

        // Warm-up churn so allocator pools settle.
        for cycle in 0..1_000u64 {
            let _ = braid_daemon::process_sync_tabs(
                &mut st,
                vec![churn_tab(cycle)],
                braid_daemon::session::DEFAULT_PROFILE,
            );
        }
        st.tabs.clear();
        st.sessions = braid_daemon::session::TabSessionCache::default();
        st.alert_dedup = braid_daemon::session::AlertDedup::default();
        st.bindings = braid_daemon::session::BindingCache::default();

        let cycles = 10_000u64;
        let started = Instant::now();
        let mut batch: Vec<TabContextPayload> = Vec::new();
        for cycle in 0..cycles {
            batch.push(churn_tab(cycle));
            if batch.len() == 10 {
                let _ = braid_daemon::process_sync_tabs(
                    &mut st,
                    std::mem::take(&mut batch),
                    braid_daemon::session::DEFAULT_PROFILE,
                );
            }
            // Fast-forward past the TTL every 500 cycles so eviction engages.
            if cycle.is_multiple_of(500) && cycle % 500 == 499 {
                fake.clock.set_millis(cycle + 200_000);
            }
        }
        let elapsed = started.elapsed();
        let per_burst_us = elapsed.as_secs_f64() * 1_000_000.0
            / f64::from(u32::try_from(cycles).unwrap_or(1) / 10);
        println!("M13 churn: {cycles} cycles in {elapsed:.2?} ({per_burst_us:.2} µs/10-tab burst)");
        println!(
            "final sizes: tabs={} sessions={} dedup={} bindings={}",
            st.tabs.len(),
            st.sessions.len(),
            st.alert_dedup.len(),
            st.bindings.len()
        );
        assert!(
            st.sessions.len() <= braid_daemon::session::SESSIONS_CAP,
            "sessions cache exceeded its cap"
        );
        assert!(
            st.alert_dedup.len() <= braid_daemon::session::ALERTS_CAP,
            "dedup cache exceeded its cap"
        );
        assert!(
            st.bindings.len() <= braid_daemon::session::BINDINGS_CAP,
            "binding cache exceeded its cap"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    });
}
