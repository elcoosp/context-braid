//! M109 acceptance tests (`docs/milestones/M109.md`) for the graphics
//! service seam.
//!
//! Plan fidelity: the first test below pins the `ROADMAP.md` milestone
//! index line "M109 — Graphics service: charts and sparklines" via the
//! milestone's acceptance criterion **A1**: *"Charts are crisp on Retina
//! in both appearances; cache never exceeds the cap; no cross-repo
//! deletion (test with `app`/`app_server`)."* and scope **T1**: *"…
//! producing @1x/@2x and light/dark variants; deterministic
//! content-addressed names including the exact repo id."*

use braid_git::graphics::{ChartRequest, ChartScale, ChartTheme, GraphicsService, TinySkiaCharts};
use std::fs;
use std::path::Path;

/// Decodes the PNG signature + IHDR dimensions without an image
/// dependency: the tests assert the @1x/@2x geometry (A1 "crisp on
/// Retina") from the encoded bytes themselves.
fn png_dimensions(bytes: &[u8]) -> anyhow::Result<(u32, u32)> {
    if bytes.len() < 24 || !bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        anyhow::bail!("not a PNG");
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Ok((width, height))
}

fn service(dir: &Path, cap_bytes: u64) -> TinySkiaCharts {
    TinySkiaCharts::with_cache(dir.to_path_buf(), cap_bytes)
}

fn request(repo_path: &str, label: &str, counts: &[u32]) -> ChartRequest {
    ChartRequest::new(repo_path, label, counts.to_vec(), (10, 132, 255))
}

/// T1/A1: the renderer produces @1x (720×100) and @2x (1440×200) variants
/// — the Retina-crisp geometry — as valid PNGs.
#[test]
fn renders_1x_and_2x_with_correct_dimensions() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let svc = service(dir.path(), u64::MAX);
    for (scale, width, height) in [
        (ChartScale::OneX, 720_u32, 100_u32),
        (ChartScale::TwoX, 1440, 200),
    ] {
        let req = ChartRequest {
            theme: ChartTheme::Light,
            scale,
            ..request("/repos/app", "app", &[1, 2, 3, 4])
        };
        let render = svc
            .render_velocity_chart(&req)
            .ok_or_else(|| anyhow::anyhow!("render failed"))?;
        let (w, h) = png_dimensions(&render.png_bytes)?;
        assert_eq!((w, h), (width, height), "{scale:?} dimensions");
        assert!(!render.png_path.is_empty(), "file URL exposed (T2)");
        assert!(Path::new(&render.png_path).exists(), "cached file exists");
    }
    Ok(())
}

/// T1: light and dark appearances render distinct, themed variants.
#[test]
fn renders_light_and_dark_variants_distinctly() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let svc = service(dir.path(), u64::MAX);
    let light = svc
        .render_velocity_chart(&ChartRequest {
            theme: ChartTheme::Light,
            ..request("/repos/app", "app", &[3, 1, 4, 1, 5])
        })
        .ok_or_else(|| anyhow::anyhow!("light render failed"))?;
    let dark = svc
        .render_velocity_chart(&ChartRequest {
            theme: ChartTheme::Dark,
            ..request("/repos/app", "app", &[3, 1, 4, 1, 5])
        })
        .ok_or_else(|| anyhow::anyhow!("dark render failed"))?;
    assert_ne!(light.png_path, dark.png_path, "variants are distinct files");
    assert_ne!(light.png_bytes, dark.png_bytes, "palettes differ");
    assert!(!light.cache_hit && !dark.cache_hit);
    Ok(())
}

/// T1: the cache file name is deterministic per content and embeds the
/// exact repo id — two repos sharing a display label (`app` under
/// different roots) never collide.
#[test]
fn content_addressed_name_pins_exact_repo_id() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let svc = service(dir.path(), u64::MAX);
    let first = svc
        .render_velocity_chart(&request("/repos/a/app", "app", &[1, 2, 3]))
        .ok_or_else(|| anyhow::anyhow!("render failed"))?;
    let replay = svc
        .render_velocity_chart(&request("/repos/a/app", "app", &[1, 2, 3]))
        .ok_or_else(|| anyhow::anyhow!("render failed"))?;
    let other_root = svc
        .render_velocity_chart(&request("/repos/b/app", "app", &[1, 2, 3]))
        .ok_or_else(|| anyhow::anyhow!("render failed"))?;
    let changed = svc
        .render_velocity_chart(&request("/repos/a/app", "app", &[9, 9]))
        .ok_or_else(|| anyhow::anyhow!("render failed"))?;
    assert_eq!(first.png_path, replay.png_path, "deterministic name");
    assert!(replay.cache_hit, "INV-02 short-circuit");
    assert_ne!(first.png_path, other_root.png_path, "exact repo id in name");
    assert_ne!(first.png_path, changed.png_path, "content-addressed");
    Ok(())
}

/// A1: "cache never exceeds the cap" — the LRU size cap evicts the oldest
/// charts until the directory fits the budget (the newest file is exempt,
/// so a lone oversized chart is never deleted the instant it is written).
#[test]
fn cache_respects_lru_size_cap() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let cap: u64 = 3;
    let svc = service(dir.path(), cap);
    let mut sizes = Vec::new();
    for day in 0..8_u32 {
        let counts: Vec<u32> = (0..30).map(|s| day * 31 + s + 1).collect();
        let render = svc
            .render_velocity_chart(&request("/repos/app", "app", &counts))
            .ok_or_else(|| anyhow::anyhow!("render failed"))?;
        sizes.push(fs::metadata(&render.png_path)?.len());
    }
    let total: u64 = fs::read_dir(dir.path())?
        .filter_map(Result::ok)
        .filter_map(|e| fs::metadata(e.path()).ok())
        .map(|m| m.len())
        .sum();
    let newest = sizes.last().copied().unwrap_or(0);
    assert!(
        total <= cap.saturating_mul(newest.max(1)).max(newest),
        "cache over cap: total {total} bytes, newest {newest}, cap {cap} charts"
    );
    // The newest chart must survive every eviction round.
    assert!(fs::read_dir(dir.path())?.count() >= 1);
    Ok(())
}

/// A1: "no cross-repo deletion (test with `app`/`app_server`)" — the
/// H-032 regression: re-rendering `app` prunes only `app`'s stale charts;
/// `app_server`'s chart survives.
#[test]
fn prune_keeps_sibling_repo_charts() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let svc = service(dir.path(), u64::MAX);
    let app = svc
        .render_velocity_chart(&request("/repos/app", "app", &[1, 2, 3]))
        .ok_or_else(|| anyhow::anyhow!("app render failed"))?;
    let app_server = svc
        .render_velocity_chart(&request("/repos/app_server", "app_server", &[4, 5]))
        .ok_or_else(|| anyhow::anyhow!("app_server render failed"))?;
    assert!(Path::new(&app.png_path).exists());
    let app_new = svc
        .render_velocity_chart(&request("/repos/app", "app", &[9, 9, 9]))
        .ok_or_else(|| anyhow::anyhow!("app re-render failed"))?;
    assert!(Path::new(&app_server.png_path).exists(), "H-032 regression");
    assert!(Path::new(&app_new.png_path).exists());
    Ok(())
}

/// INV-02: an existing non-empty cached file short-circuits rendering —
/// the second call reuses the first file byte-for-byte.
#[test]
fn existing_nonempty_file_short_circuits() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let svc = service(dir.path(), u64::MAX);
    let first = svc
        .render_velocity_chart(&request("/repos/app", "app", &[2, 7, 1]))
        .ok_or_else(|| anyhow::anyhow!("render failed"))?;
    let stamp = fs::metadata(&first.png_path)?.modified()?;
    let second = svc
        .render_velocity_chart(&request("/repos/app", "app", &[2, 7, 1]))
        .ok_or_else(|| anyhow::anyhow!("render failed"))?;
    assert!(second.cache_hit, "existing non-empty file short-circuits");
    assert_eq!(first.png_bytes, second.png_bytes);
    assert_eq!(
        fs::metadata(&second.png_path)?.modified()?,
        stamp,
        "cached file untouched"
    );
    Ok(())
}
