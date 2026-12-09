//! M109 graphics-service demo (`docs/milestones/M109.md`): renders the
//! commit-velocity chart for a synthetic repo in all four variants
//! (light/dark × @1x/@2x) into a throwaway cache directory, prints the
//! content-addressed cache names and the per-variant render cost, and
//! re-renders once to show the INV-02 cache short-circuit.
//!
//! Run: `cargo run -p braid-git --example graphics_demo`

use braid_git::graphics::{ChartRequest, ChartScale, ChartTheme, GraphicsService, TinySkiaCharts};
use std::time::Instant;

fn counts(seed: u64) -> Vec<u32> {
    (0..30_u32)
        .map(|day| u32::try_from((seed * 13 + u64::from(day) * 11) % 19).unwrap_or(0))
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let service = TinySkiaCharts::with_cache(dir.path().to_path_buf(), 1 << 20);

    let variants = [
        (ChartTheme::Light, ChartScale::OneX),
        (ChartTheme::Dark, ChartScale::OneX),
        (ChartTheme::Light, ChartScale::TwoX),
        (ChartTheme::Dark, ChartScale::TwoX),
    ];
    for (theme, scale) in variants {
        let request = ChartRequest {
            theme,
            scale,
            ..ChartRequest::new(
                "/demo/agents-dashboard",
                "agents-dashboard",
                counts(u64::from(theme == ChartTheme::Dark)),
                (10, 132, 255),
            )
        };
        let started = Instant::now();
        let render = service
            .render_velocity_chart(&request)
            .ok_or_else(|| anyhow::anyhow!("chart render failed"))?;
        let micros = started.elapsed().as_micros();
        println!(
            "{:?} {:?} {}×{} px · {} bytes · {micros} µs · cache_hit={} · {}",
            render.theme,
            render.scale,
            render.width_px,
            render.height_px,
            render.png_bytes.len(),
            render.cache_hit,
            render.png_path,
        );
    }

    // INV-02: the same request again reuses the cached file.
    let repeat = ChartRequest::new(
        "/demo/agents-dashboard",
        "agents-dashboard",
        counts(0),
        (10, 132, 255),
    );
    let again = service
        .render_velocity_chart(&repeat)
        .ok_or_else(|| anyhow::anyhow!("chart render failed"))?;
    println!(
        "replay: cache_hit={} · {} bytes reused from {}",
        again.cache_hit,
        again.png_bytes.len(),
        again.png_path,
    );
    Ok(())
}
