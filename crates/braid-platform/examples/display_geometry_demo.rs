//! M65 demo (`docs/milestones/M65.md`): the display topology and window
//! geometry model — containment with negative origins and mixed scales,
//! Retina backing-pixel conversion, hot-plug diffs (A2: total, never a
//! crash) and the exact occlusion-suppression decisions (T3) on a recorded
//! two-display stack, exercised through the fake platform exactly like the
//! daemon calls it.
//!
//! Run with `cargo run -p braid-platform --example display_geometry_demo`.

use braid_model::WindowBounds;
use braid_platform::geometry::{DisplayInfo, DisplayTopology, topology_change};
use braid_platform::occlusion::{ScreenWindowRect, decide_suppression};

fn display(id: u64, left: f64, top: f64, width: f64, height: f64, scale: f64) -> DisplayInfo {
    DisplayInfo {
        id,
        bounds: WindowBounds {
            left,
            top,
            width,
            height,
        },
        scale_factor: scale,
    }
}

fn rect(owner: &str, left: f64, top: f64, width: f64, height: f64) -> ScreenWindowRect {
    ScreenWindowRect {
        owner_low: owner.to_string(),
        left,
        top,
        width,
        height,
    }
}

fn main() {
    // T2: a three-display topology — main at the origin, a Retina display
    // left of it (negative origin), a mixed-scale display right of it.
    let topology = DisplayTopology::new(vec![
        display(1, 0.0, 0.0, 1920.0, 1080.0, 1.0),
        display(2, -1512.0, -320.0, 1512.0, 982.0, 2.0),
        display(3, 1920.0, 0.0, 2560.0, 1440.0, 2.0),
    ]);
    println!("== M65 display topology ==");
    println!(
        "  point (-100, -20)  -> display {:?}, backing {:?}",
        topology.display_containing(-100.0, -20.0).map(|d| d.id),
        topology.to_backing_pixels(-100.0, -20.0)
    );
    println!(
        "  point (2500, 700)  -> display {:?}, backing {:?}",
        topology.display_containing(2500.0, 700.0).map(|d| d.id),
        topology.to_backing_pixels(2500.0, 700.0)
    );

    // T2/A2: hot-plug — the Retina display unplugs, a new one appears.
    let after = DisplayTopology::new(vec![
        display(1, 0.0, 0.0, 1920.0, 1080.0, 1.0),
        display(4, 1920.0, 0.0, 1080.0, 1920.0, 1.0),
        display(3, 3200.0, 0.0, 2560.0, 1440.0, 2.0),
    ]);
    let change = topology_change(topology.displays(), after.displays());
    println!("\n== hot-plug diff ==");
    println!(
        "  added={:?} removed={:?} moved={:?}",
        change.added, change.removed, change.resized
    );

    // T3: recorded two-display stack — the browser window sits on display
    // 2; one occluder is anchored on display 1 stretching across the seam
    // over the target, one occluder lives on display 2.
    let stack = vec![
        rect("finder", 1900.0, 100.0, 1300.0, 800.0),
        rect("preview", 2400.0, 200.0, 500.0, 400.0),
        rect("brave", 2000.0, 100.0, 1000.0, 800.0),
    ];
    let target = WindowBounds {
        left: 2000.0,
        top: 100.0,
        width: 1000.0,
        height: 800.0,
    };
    let blind = decide_suppression(&stack, &DisplayTopology::default(), "brave", Some(target));
    let decided = decide_suppression(&stack, &topology, "brave", Some(target));
    println!("\n== suppression decision for the browser window ==");
    println!(
        "  without topology: visible={:?} ratio={:?} reason={:?}",
        blind.visible_enough, blind.visible_ratio, blind.reason
    );
    println!(
        "  with    topology: visible={:?} ratio={:?} reason={:?}",
        decided.visible_enough, decided.visible_ratio, decided.reason
    );
}
