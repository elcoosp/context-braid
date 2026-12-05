//! M20 T3 — prebuild the macOS `.icns` icon set **at build time**.
//!
//! The M0 installer shelled out to `sips`/`iconutil` at install time (and
//! ignored their failures, so many installs silently shipped no icon).
//! The icon set is now generated once, deterministically, as part of the
//! build: the source squircle PNG (`docs/icon-squircle.png`) is resized to
//! the standard icon sizes and packed into an `AppIcon.icns` container in
//! `OUT_DIR`, which the installer embeds via `include_bytes!`.
//!
//! The ICNS container layout follows the documented format: an `icns` magic
//! word and total-length header, then one chunk per icon (4-byte type code,
//! 4-byte big-endian chunk length, PNG payload).

use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
use image::{ExtendedColorType, ImageEncoder, ImageReader};
use std::env;
use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

/// (ICNS type code, pixel edge length) pairs covering the standard set.
/// `ic07`–`ic10` are the 1x slots, `ic11`–`ic14` the 2x slots.
const ICON_SIZES: [(&str, u32); 8] = [
    ("ic11", 32),
    ("ic12", 64),
    ("ic13", 256),
    ("ic14", 512),
    ("ic07", 128),
    ("ic08", 256),
    ("ic09", 512),
    ("ic10", 1024),
];

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    // crates/braid-cli → repo root.
    let repo_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .unwrap_or(&manifest_dir)
        .to_path_buf();
    let source = repo_root.join("docs/icon-squircle.png");
    println!("cargo:rerun-if-changed=docs/icon-squircle.png");
    println!("cargo:rerun-if-changed=build.rs");

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap_or_default());
    let destination = out_dir.join("AppIcon.icns");
    if let Err(err) = generate_icns(&source, &destination) {
        // Build scripts cannot return Result; exit non-zero without
        // panicking (workspace lints deny `panic`).
        eprintln!("prebuilding AppIcon.icns failed: {err}");
        std::process::exit(1);
    }
}

fn generate_icns(source: &Path, destination: &Path) -> Result<(), String> {
    let source_image = ImageReader::open(source)
        .map_err(|e| format!("opening {}: {e}", source.display()))?
        .decode()
        .map_err(|e| format!("decoding {}: {e}", source.display()))?
        .to_rgba8();
    let (src_w, src_h) = (source_image.width(), source_image.height());
    if src_w != src_h {
        return Err(format!("icon source must be square, got {src_w}x{src_h}"));
    }

    let mut payload: Vec<u8> = Vec::new();
    for (kind, edge) in ICON_SIZES {
        let resized = image::imageops::resize(&source_image, edge, edge, FilterType::Lanczos3);
        let mut png: Vec<u8> = Vec::new();
        let encoder = PngEncoder::new(BufWriter::new(&mut png));
        encoder
            .write_image(resized.as_raw(), edge, edge, ExtendedColorType::Rgba8)
            .map_err(|e| format!("encoding {edge}x{edge} png: {e}"))?;
        payload.extend_from_slice(kind.as_bytes());
        let chunk_len = u32::try_from(png.len() + 8).map_err(|e| e.to_string())?;
        payload.extend_from_slice(&chunk_len.to_be_bytes());
        payload.extend_from_slice(&png);
    }

    let mut file: Vec<u8> = Vec::with_capacity(payload.len() + 8);
    file.extend_from_slice(b"icns");
    let total = u32::try_from(payload.len() + 8).map_err(|e| e.to_string())?;
    file.extend_from_slice(&total.to_be_bytes());
    file.extend_from_slice(&payload);
    fs::write(destination, &file).map_err(|e| format!("writing {}: {e}", destination.display()))?;
    Ok(())
}
