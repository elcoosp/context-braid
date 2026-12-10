//! The M109 graphics service (`docs/milestones/M109.md`): crisp, themed,
//! cached commit-velocity charts rendered through a dedicated seam,
//! replacing the former 584-line hand-rolled rasterizer (`chart_png.rs`).
//!
//! > **T1.** Replace with a renderer (tiny-skia …) producing @1x/@2x and
//! > light/dark variants; deterministic content-addressed names including
//! > the exact repo id.
//! > **T2.** Store in the per-user cache directory (0700) with LRU size
//! > cap; expose via protocol as bytes or file URL.
//! > **T3.** Remove bespoke PNG encoder and numeric hacks.
//!
//! [`GraphicsService`] is the seam; [`TinySkiaCharts`] is the production
//! implementation: anti-aliased tiny-skia paths (the per-pixel numeric
//! hacks of H-033 are gone with the `Canvas`), tiny-skia PNG encoding
//! (the bespoke adler32/crc32/zlib writer is gone), SHA-256 content-
//! addressed cache names embedding the exact repository id (INV-02), the
//! H-005 per-user 0700 cache directory, the H-032 exact-stem prune so
//! `app` and `app_server` never delete each other's charts, and the T2
//! LRU byte cap (INV-13: every cache has a cap and an eviction policy).

use num_traits::ToPrimitive;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::SystemTime;
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, Transform,
};

/// @1x chart width (T1 geometry; @2x doubles it).
const BASE_WIDTH: f32 = 720.0;
/// @1x chart height.
const BASE_HEIGHT: f32 = 100.0;
/// Cache format version, part of every cache file name.
const FORMAT: &str = "v4";
/// The T2 LRU cache budget (a chart is ~10–40 KB).
pub const DEFAULT_CACHE_CAP_BYTES: u64 = 24 * 1024 * 1024;

/// The chart appearance (T1: light/dark variants).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartTheme {
    /// Light backgrounds (the cockpit's default appearance).
    Light,
    /// Dark backgrounds (dark-mode front-ends).
    Dark,
}

impl ChartTheme {
    /// The cache-name vocabulary.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// The rendering density (T1: @1x/@2x variants).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartScale {
    /// 720×100 standard density.
    OneX,
    /// 1440×200 Retina density.
    TwoX,
}

impl ChartScale {
    /// The pixel multiplier the scale applies to all geometry.
    #[must_use]
    pub fn multiplier(self) -> f32 {
        match self {
            Self::OneX => 1.0,
            Self::TwoX => 2.0,
        }
    }
}

/// One render request: exact repository identity, the 30-day commit
/// histogram, the accent color and the wanted variant.
#[derive(Debug, Clone)]
pub struct ChartRequest {
    /// The exact repository id (absolute path) the name pins (T1).
    pub repo_path: String,
    /// The display label used in file names (sanitized).
    pub repo_label: String,
    /// The 30-day commit counts (one slot per day).
    pub counts: Vec<u32>,
    /// The accent RGB triple (branch-state color).
    pub accent: (u8, u8, u8),
    /// The wanted appearance (T1).
    pub theme: ChartTheme,
    /// The wanted density (T1).
    pub scale: ChartScale,
}

impl ChartRequest {
    /// A light @1x request (the payload's historical variant); override
    /// `theme`/`scale` for the other variants.
    #[must_use]
    pub fn new(repo_path: &str, repo_label: &str, counts: Vec<u32>, accent: (u8, u8, u8)) -> Self {
        Self {
            repo_path: repo_path.to_string(),
            repo_label: repo_label.to_string(),
            counts,
            accent,
            theme: ChartTheme::Light,
            scale: ChartScale::OneX,
        }
    }
}

/// The render outcome: the PNG as bytes **and** as a file-URL-ready cache
/// path (T2), plus which variant was served.
#[derive(Debug, Clone)]
pub struct ChartRender {
    /// The cache file path (front-ends render `file://{path}`).
    pub png_path: String,
    /// The encoded PNG bytes (T2: "bytes or file URL" — both).
    pub png_bytes: Vec<u8>,
    /// `true` when an existing non-empty cache file was reused (INV-02).
    pub cache_hit: bool,
    /// The served appearance.
    pub theme: ChartTheme,
    /// The served density.
    pub scale: ChartScale,
    /// Encoded pixel width.
    pub width_px: u32,
    /// Encoded pixel height.
    pub height_px: u32,
}

/// The graphics seam (M109): every chart renders through one service so
/// caching, theming and density stay consistent.
pub trait GraphicsService: Send + Sync {
    /// Renders (or reuses) the commit-velocity chart for `request`;
    /// `None` when rendering or the cache failed (callers degrade to an
    /// empty path, as before).
    fn render_velocity_chart(&self, request: &ChartRequest) -> Option<ChartRender>;
}

/// The production [`GraphicsService`]: tiny-skia rendering with a
/// content-addressed, LRU-capped, 0700 cache.
#[derive(Debug, Clone)]
pub struct TinySkiaCharts {
    cache_dir: PathBuf,
    max_cache_bytes: u64,
}

impl TinySkiaCharts {
    /// A service with an explicit cache directory and byte budget (the
    /// test seam; production uses [`TinySkiaCharts::default`]).
    #[must_use]
    pub fn with_cache(cache_dir: PathBuf, max_cache_bytes: u64) -> Self {
        Self {
            cache_dir,
            max_cache_bytes,
        }
    }

    /// Creates the cache directory 0700 (H-005) and returns it.
    fn ensure_cache_dir(&self) -> Option<&PathBuf> {
        let _ = fs::create_dir_all(&self.cache_dir); // best-effort filesystem hygiene; failure is non-fatal.
        #[cfg(unix)]
        {
            let _ = fs::set_permissions(&self.cache_dir, fs::Permissions::from_mode(0o700)); // best-effort filesystem hygiene; failure is non-fatal.
        }
        self.cache_dir.is_dir().then_some(&self.cache_dir)
    }

    /// Prunes this repo's stale charts by exact stem (H-032: no sibling
    /// may be touched) and LRU-evicts the oldest charts until the cache
    /// fits the T2 byte cap (INV-13).
    fn prune(&self, own_stem: &str, keep: &PathBuf) {
        let Ok(entries) = fs::read_dir(&self.cache_dir) else {
            return;
        };
        let mut files: Vec<(PathBuf, SystemTime, u64)> = entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if &path == keep {
                    return None;
                }
                let meta = entry.metadata().ok()?;
                Some((
                    path,
                    meta.modified().ok().unwrap_or(SystemTime::UNIX_EPOCH),
                    meta.len(),
                ))
            })
            .collect();
        files.retain(|(path, _mtime, _size)| {
            let stale = path
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(|name| name.starts_with(own_stem));
            if stale {
                let _ = fs::remove_file(path); // best-effort filesystem hygiene; failure is non-fatal.
            }
            !stale
        });
        let mut total: u64 = files.iter().map(|(_p, _m, size)| *size).sum();
        if total <= self.max_cache_bytes {
            return;
        }
        files.sort_by_key(|(_p, mtime, _size)| *mtime);
        for (path, _mtime, size) in files {
            if total <= self.max_cache_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total -= size;
            }
        }
    }
}

impl Default for TinySkiaCharts {
    fn default() -> Self {
        Self::with_cache(chart_cache_dir(), DEFAULT_CACHE_CAP_BYTES)
    }
}

impl GraphicsService for TinySkiaCharts {
    fn render_velocity_chart(&self, request: &ChartRequest) -> Option<ChartRender> {
        let dir = self.ensure_cache_dir()?;
        let width = f_px(BASE_WIDTH * request.scale.multiplier());
        let height = f_px(BASE_HEIGHT * request.scale.multiplier());
        let stem = repo_stem(request);
        let out_path = dir.join(format!("{stem}_{}.png", content_signature(request)));

        // INV-02: an existing non-empty file short-circuits rendering.
        if let Ok(meta) = fs::metadata(&out_path)
            && meta.len() > 0
            && let Ok(bytes) = fs::read(&out_path)
        {
            return Some(ChartRender {
                png_path: out_path.to_string_lossy().into_owned(),
                png_bytes: bytes,
                cache_hit: true,
                theme: request.theme,
                scale: request.scale,
                width_px: width,
                height_px: height,
            });
        }
        let png_bytes = render_png(request)?;
        if fs::write(&out_path, &png_bytes).is_err() {
            return None;
        }
        self.prune(&stem, &out_path);
        Some(ChartRender {
            png_path: out_path.to_string_lossy().into_owned(),
            png_bytes,
            cache_hit: false,
            theme: request.theme,
            scale: request.scale,
            width_px: width,
            height_px: height,
        })
    }
}

/// The process-wide production service (the daemon renders through it).
#[must_use]
pub fn default_service() -> &'static dyn GraphicsService {
    static SERVICE: OnceLock<TinySkiaCharts> = OnceLock::new();
    SERVICE.get_or_init(TinySkiaCharts::default)
}

/// H-005: charts live in the per-user cache directory, never `/tmp`.
#[must_use]
fn chart_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("ContextBraid")
        .join("charts")
}

/// `{safe-label}_v4_p{sha256(repo-path)[..8]}_{theme}_{scale}` — the
/// exact repo id rides the stem (T1) so the prune can never touch a
/// sibling (H-032), and the variant suffix keeps sibling *variants* of
/// the same repo out of each other's prune range (only stale signatures
/// of one variant are pruned; the LRU cap bounds the rest).
fn repo_stem(request: &ChartRequest) -> String {
    let safe: String = request
        .repo_label
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "{safe}_{FORMAT}_p{}_{}_{}",
        hex_prefix(&sha256(request.repo_path.as_bytes()), 8),
        request.theme.as_str(),
        scale_tag(request.scale),
    )
}

fn scale_tag(scale: ChartScale) -> &'static str {
    match scale {
        ChartScale::OneX => "1x",
        ChartScale::TwoX => "2x",
    }
}

/// The content-addressed signature (T1): counts, accent, theme, scale.
fn content_signature(request: &ChartRequest) -> String {
    let mut hasher = Sha256::new();
    hasher.update(request.repo_path.as_bytes());
    hasher.update([0]);
    for count in &request.counts {
        hasher.update(count.to_be_bytes());
    }
    hasher.update([request.accent.0, request.accent.1, request.accent.2, 0]);
    hasher.update(request.theme.as_str());
    hasher.update(request.scale.multiplier().to_be_bytes());
    hex_prefix(&hasher.finalize(), 16)
}

fn sha256(data: &[u8]) -> impl AsRef<[u8]> {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize()
}

fn hex_prefix(digest: &impl AsRef<[u8]>, hex_len: usize) -> String {
    let mut hex = String::with_capacity(hex_len);
    for byte in digest.as_ref().iter().take(hex_len.div_ceil(2)) {
        // String writes cannot fail: the io::Result is deliberately discarded (M29 T2).
        let _ = write!(hex, "{byte:02x}");
    }
    hex.truncate(hex_len);
    hex
}

/// Honest numeric narrowing (H-033): `num-traits`, no bit hacks.
fn f_px(value: f32) -> u32 {
    value.round().to_u32().unwrap_or(0)
}

fn u32_f32(value: u32) -> f32 {
    value.to_f32().unwrap_or(0.0)
}

fn usize_f32(value: usize) -> f32 {
    value.to_f32().unwrap_or(0.0)
}

type Pt = (f32, f32);

/// The themed neutral colors (T1 light/dark variants).
struct Palette {
    line: Paint<'static>,
    text: Paint<'static>,
    tick: Paint<'static>,
    grid: Paint<'static>,
}

impl Palette {
    fn of(theme: ChartTheme) -> Self {
        let (line, text, tick, grid) = match theme {
            ChartTheme::Light => (
                (132, 136, 144, 0.22),
                (120, 125, 134, 0.80),
                (132, 136, 144, 0.32),
                (142, 142, 147, 0.09),
            ),
            ChartTheme::Dark => (
                (94, 97, 104, 0.30),
                (186, 190, 198, 0.80),
                (112, 115, 122, 0.40),
                (152, 154, 160, 0.12),
            ),
        };
        Self {
            line: paint(line),
            text: paint(text),
            tick: paint(tick),
            grid: paint(grid),
        }
    }
}

fn paint((red, green, blue, alpha): (u8, u8, u8, f32)) -> Paint<'static> {
    let mut styled = Paint::default();
    styled.set_color_rgba8(red, green, blue, a8(alpha));
    styled.anti_alias = true;
    styled
}

fn a8(alpha: f32) -> u8 {
    (alpha.clamp(0.0, 1.0) * 255.0)
        .round()
        .to_u8()
        .unwrap_or(255)
}

fn fill_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, paint: &Paint<'static>) {
    if let Some(rect) = Rect::from_xywh(x, y, w, h) {
        pixmap.fill_rect(rect, paint, Transform::identity(), None);
    }
}

fn fill_disc(pixmap: &mut Pixmap, cx: f32, cy: f32, radius: f32, paint: &Paint<'static>) {
    let mut pb = PathBuilder::new();
    pb.push_circle(cx, cy, radius);
    if let Some(path) = pb.finish() {
        pixmap.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
}

/// The sqrt-scaled anchors (the historical geometry, unchanged).
fn build_anchors(counts: &[u32], width: f32, height: f32) -> (Vec<Pt>, f32) {
    let data: Vec<f32> = if counts.is_empty() {
        vec![0.0; 30]
    } else {
        counts.iter().map(|&val| u32_f32(val)).collect()
    };
    let max_val = data.iter().copied().fold(1.0_f32, f32::max);
    let (pad_x, pad_top, pad_bot) = (12.0_f32, 28.0_f32, 8.0_f32);
    let base_y = height - pad_bot;
    let denom = usize_f32(data.len().saturating_sub(1).max(1));
    let anchors: Vec<Pt> = data
        .iter()
        .enumerate()
        .map(|(idx, &val)| {
            (
                pad_x + (usize_f32(idx) / denom) * (width - pad_x * 2.0),
                base_y - (val / max_val).sqrt() * (height - pad_top - pad_bot),
            )
        })
        .collect();
    (anchors, base_y)
}

/// Catmull-Rom smoothing as cubic béziers (C¹ continuous): the stroke
/// path and the fill-under-curve path, built in one walk.
fn build_curve_paths(anchors: &[Pt], base_y: f32) -> Option<(Path, Path)> {
    let (&first, rest) = anchors.split_first()?;
    let last = *anchors.last()?;
    let (mut sb, mut fb) = (PathBuilder::new(), PathBuilder::new());
    sb.move_to(first.0, first.1);
    fb.move_to(first.0, first.1);
    for (idx, &p1) in rest.iter().enumerate() {
        let p0 = anchors[idx.saturating_sub(1)];
        let p2 = anchors[idx + 1];
        let p3 = anchors[(idx + 2).min(anchors.len() - 1)];
        let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
        let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
        sb.cubic_to(c1.0, c1.1, c2.0, c2.1, p2.0, p2.1);
        fb.cubic_to(c1.0, c1.1, c2.0, c2.1, p2.0, p2.1);
    }
    fb.line_to(last.0, base_y);
    fb.line_to(first.0, base_y);
    fb.close();
    Some((sb.finish()?, fb.finish()?))
}

/// Renders the full chart to PNG bytes (T3: tiny-skia paints, tiny-skia
/// encodes — no bespoke rasterizer or zlib writer).
fn render_png(request: &ChartRequest) -> Option<Vec<u8>> {
    let mult = request.scale.multiplier();
    let width = BASE_WIDTH * mult;
    let height = BASE_HEIGHT * mult;
    let mut pixmap = Pixmap::new(f_px(width), f_px(height))?;
    let palette = Palette::of(request.theme);
    let (anchors, base_y) = build_anchors(&request.counts, width, height);
    let (left_x, right_x, base_row) = (anchors.first()?.0, anchors.last()?.0, height - 6.0 * mult);

    for ratio in [0.0_f32, 0.5] {
        let gy = base_y - ratio * (height - 36.0 * mult);
        let mut gx = 12.0 * mult;
        while gx < width - 12.0 * mult {
            fill_rect(&mut pixmap, gx, gy, mult, mult, &palette.grid);
            gx += 6.0 * mult;
        }
    }
    let mut ax = left_x;
    while ax <= right_x {
        fill_rect(&mut pixmap, ax, base_row, 2.0 * mult, mult, &palette.line);
        ax += 6.0 * mult;
    }
    for step in 0..=4_u8 {
        let tx = left_x + (right_x - left_x) * (usize_f32(usize::from(step)) / 4.0);
        fill_rect(
            &mut pixmap,
            tx,
            base_row - 4.0 * mult,
            mult,
            5.0 * mult,
            &palette.tick,
        );
    }

    if let Some((stroke_path, fill_path)) = build_curve_paths(&anchors, base_y) {
        let accent = request.accent;
        let fill = paint((accent.0, accent.1, accent.2, 0.07));
        pixmap.fill_path(
            &fill_path,
            &fill,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        let stroke_paint = paint((accent.0, accent.1, accent.2, 0.88));
        let stroke = Stroke {
            width: 1.85 * mult,
            miter_limit: 4.0,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            dash: None,
        };
        pixmap.stroke_path(
            &stroke_path,
            &stroke_paint,
            &stroke,
            Transform::identity(),
            None,
        );
    }

    let max_val = request.counts.iter().copied().max().unwrap_or(0);
    if max_val > 0
        && let Some((peak_idx, _)) = request.counts.iter().enumerate().max_by_key(|&(_i, &v)| v)
        && let Some(&(px, py)) = anchors.get(peak_idx)
    {
        let dotted = paint((request.accent.0, request.accent.1, request.accent.2, 0.24));
        let mut dy = py + 5.0 * mult;
        while dy < base_row - 2.0 * mult {
            fill_rect(&mut pixmap, px, dy, mult, mult, &dotted);
            dy += 4.0 * mult;
        }
        fill_disc(
            &mut pixmap,
            px,
            py,
            2.0 * mult,
            &paint((request.accent.0, request.accent.1, request.accent.2, 0.85)),
        );
    }
    if let Some(&(lx, ly)) = anchors.last() {
        let accent = request.accent;
        fill_disc(
            &mut pixmap,
            lx,
            ly,
            6.0 * mult,
            &paint((accent.0, accent.1, accent.2, 0.14)),
        );
        fill_disc(
            &mut pixmap,
            lx,
            ly,
            2.6 * mult,
            &paint((accent.0, accent.1, accent.2, 0.95)),
        );
    }

    draw_label(&mut pixmap, left_x, 5.0 * mult, "30D", mult, &palette.text);
    let peak_label = if max_val > 0 {
        format!("PEAK {max_val}/D")
    } else {
        "IDLE".to_string()
    };
    let label_w = usize_f32(peak_label.chars().count()) * 8.0 * mult;
    draw_label(
        &mut pixmap,
        (right_x - label_w).max(left_x + 40.0 * mult),
        5.0 * mult,
        &peak_label,
        mult,
        &palette.text,
    );
    pixmap.encode_png().ok()
}

/// The 5×3 micro-glyph labels (tiny-skia has no text; the table rides
/// over unchanged from the former renderer).
const GLYPHS: &[(&str, [u8; 5])] = &[
    ("0", [0b111, 0b101, 0b101, 0b101, 0b111]),
    ("1", [0b010, 0b110, 0b010, 0b010, 0b111]),
    ("2", [0b111, 0b001, 0b111, 0b100, 0b111]),
    ("3", [0b111, 0b001, 0b111, 0b001, 0b111]),
    ("4", [0b101, 0b101, 0b111, 0b001, 0b001]),
    ("5", [0b111, 0b100, 0b111, 0b001, 0b111]),
    ("6", [0b111, 0b100, 0b111, 0b101, 0b111]),
    ("7", [0b111, 0b001, 0b010, 0b010, 0b010]),
    ("8", [0b111, 0b101, 0b111, 0b101, 0b111]),
    ("9", [0b111, 0b101, 0b111, 0b001, 0b111]),
    ("A", [0b010, 0b101, 0b111, 0b101, 0b101]),
    ("D", [0b110, 0b101, 0b101, 0b101, 0b110]),
    ("E", [0b111, 0b100, 0b110, 0b100, 0b111]),
    ("I", [0b111, 0b010, 0b010, 0b010, 0b111]),
    ("K", [0b101, 0b101, 0b110, 0b101, 0b101]),
    ("L", [0b100, 0b100, 0b100, 0b100, 0b111]),
    ("P", [0b110, 0b101, 0b110, 0b100, 0b100]),
    ("/", [0b001, 0b001, 0b010, 0b100, 0b100]),
    (" ", [0b000, 0b000, 0b000, 0b000, 0b000]),
];

fn draw_label(
    pixmap: &mut Pixmap,
    mut px: f32,
    py: f32,
    text: &str,
    mult: f32,
    color: &Paint<'static>,
) {
    let cell = 2.0 * mult;
    for ch in text.chars() {
        if let Some((_, rows)) = GLYPHS.iter().find(|(glyph, _)| glyph.starts_with(ch)) {
            for (ry, bits) in rows.iter().enumerate() {
                for rx in 0..3_u8 {
                    if (bits >> (2 - rx)) & 1 == 1 {
                        fill_rect(
                            pixmap,
                            px + f32::from(rx) * cell,
                            py + usize_f32(ry) * cell,
                            cell,
                            cell,
                            color,
                        );
                    }
                }
            }
        }
        px += 8.0 * mult;
    }
}
