//! Window-occlusion geometry: pure 2D z-order math shared by the macOS
//! CoreGraphics capture and (from M2) the deterministic fake platform.
//!
//! Since M65 (`docs/milestones/M65.md`) the visible computation is exact:
//! the occluder union area is computed by a coordinate-compression sweep
//! instead of the 4×4 sample grid (T3), occluders that live on another
//! display than the target window can no longer suppress it (T2 —
//! "Why this matters": the grid ignored Spaces/displays), and every
//! decision carries an explainable [`Visibility`] reason plus the exact
//! ratio (A1: decisions match human judgment on recorded stacks).

use crate::geometry::DisplayTopology;
use braid_model::WindowBounds;

/// A captured on-screen window rectangle with its lowercased owner app name.
#[derive(Debug, Clone)]
pub struct ScreenWindowRect {
    pub owner_low: String,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// Why the suppression decision came out the way it did (M65 A1: the
/// caller can surface the reason, never a bare bool).
#[derive(Debug, Clone, PartialEq)]
pub enum Visibility {
    /// No on-screen stack captured — nothing contradicts visibility.
    EmptyStack,
    /// Unknown bounds: the topmost window belongs to the target browser.
    TargetOnTop,
    /// Unknown bounds and another app is on top.
    OtherAppOnTop,
    /// The bounds match no on-screen window of the browser.
    WindowNotFound,
    /// The window is too small to be meaningfully visible.
    WindowTooSmall,
    /// Nothing overlaps the window.
    Unoccluded,
    /// Occluded but above the visibility threshold: `{ ratio }` is the
    /// exactly-computed visible fraction.
    AboveThreshold { ratio: f64 },
    /// Occluded below the visibility threshold: `{ ratio }`.
    BelowThreshold { ratio: f64 },
}

/// One suppression decision (M65 T3): the verdict, the exact visible
/// fraction when it was computed, and the reason.
#[derive(Debug, Clone, PartialEq)]
pub struct SuppressionDecision {
    /// Whether the window is visible enough to suppress a notification.
    pub visible_enough: bool,
    /// The exact visible fraction, when bounds were known and matched.
    pub visible_ratio: Option<f64>,
    /// Why this verdict.
    pub reason: Visibility,
}

/// A window is visible enough while at least this fraction of it shows.
/// Equals the legacy 4×4 grid's 4-of-16 sample bar (M65 T3 parity).
const VISIBLE_RATIO_THRESHOLD: f64 = 0.25;

impl ScreenWindowRect {
    fn origin_display(&self, topology: &DisplayTopology) -> Option<u64> {
        topology
            .display_containing(self.left, self.top)
            .map(|display| display.id)
    }
}

/// The exact fraction of `bounds` not covered by the union of `occluders`
/// (M65 T3). Coordinate-compression sweep: O(n²) in the worst case for
/// realistic stack sizes, allocation bounded by the edge count.
#[must_use]
pub fn visible_ratio(occluders: &[ScreenWindowRect], bounds: &WindowBounds) -> f64 {
    let right = bounds.left + bounds.width;
    let bottom = bounds.top + bounds.height;
    if bounds.width <= 0.0 || bounds.height <= 0.0 {
        return 0.0;
    }
    // Clip every occluder to the target window and collect the x edges.
    let mut xs: Vec<f64> = Vec::with_capacity(occluders.len() * 2 + 2);
    let mut clipped: Vec<(f64, f64, f64, f64)> = Vec::new();
    for occ in occluders {
        let l = occ.left.max(bounds.left);
        let r = (occ.left + occ.width).min(right);
        let t = occ.top.max(bounds.top);
        let btm = (occ.top + occ.height).min(bottom);
        if l < r && t < btm {
            clipped.push((l, t, r, btm));
            xs.push(l);
            xs.push(r);
        }
    }
    if clipped.is_empty() {
        return 1.0;
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    xs.dedup();
    let mut covered = 0.0;
    for pair in xs.windows(2) {
        let (slab_l, slab_r) = (pair[0], pair[1]);
        if slab_r <= slab_l {
            continue;
        }
        // Merge the y-intervals overlapping this slab.
        let mut ys: Vec<(f64, f64)> = clipped
            .iter()
            .filter(|(l, _, r, _)| *l <= slab_l && *r >= slab_r)
            .map(|(_, t, _, btm)| (*t, *btm))
            .collect();
        ys.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for (t, btm) in ys {
            match merged.last_mut() {
                Some(last) if t <= last.1 => {
                    last.1 = last.1.max(btm);
                }
                _ => merged.push((t, btm)),
            }
        }
        let slab_cover: f64 = merged.iter().map(|(t, btm)| (btm - t).max(0.0)).sum();
        covered += (slab_r - slab_l) * slab_cover;
    }
    let total = bounds.width * bounds.height;
    1.0 - (covered / total).clamp(0.0, 1.0)
}

/// Decides whether the browser window described by `bounds` is visible
/// enough on screen given the front-to-back window `stack` and the display
/// `topology` (M65 T2/T3). Occluders whose center lies on another display
/// than the target window are ignored — windows cannot occlude across a
/// display seam, and the legacy grid wrongly suppressed on such stacks.
/// An empty topology degrades to single-display math (INV-15: unknown
/// topology, no invented displays).
#[must_use]
pub fn decide_suppression(
    stack: &[ScreenWindowRect],
    topology: &DisplayTopology,
    browser: &str,
    bounds: Option<WindowBounds>,
) -> SuppressionDecision {
    if stack.is_empty() {
        return SuppressionDecision {
            visible_enough: true,
            visible_ratio: None,
            reason: Visibility::EmptyStack,
        };
    }
    let browser_low = browser.to_lowercase();
    let Some(b) = bounds else {
        let on_top = stack
            .first()
            .is_some_and(|top| top.owner_low.contains(&browser_low));
        return SuppressionDecision {
            visible_enough: on_top,
            visible_ratio: None,
            reason: if on_top {
                Visibility::TargetOnTop
            } else {
                Visibility::OtherAppOnTop
            },
        };
    };
    if b.width <= 40.0 || b.height <= 40.0 {
        return SuppressionDecision {
            visible_enough: false,
            visible_ratio: None,
            reason: Visibility::WindowTooSmall,
        };
    }
    let Some(win_idx) = stack.iter().position(|w| {
        w.owner_low.contains(&browser_low)
            && (w.left - b.left).abs() <= 24.0
            && (w.top - b.top).abs() <= 24.0
            && (w.width - b.width).abs() <= 32.0
            && (w.height - b.height).abs() <= 32.0
    }) else {
        return SuppressionDecision {
            visible_enough: false,
            visible_ratio: None,
            reason: Visibility::WindowNotFound,
        };
    };
    let occluders = &stack[..win_idx];
    if occluders.is_empty() {
        return SuppressionDecision {
            visible_enough: true,
            visible_ratio: Some(1.0),
            reason: Visibility::Unoccluded,
        };
    }
    // M65 T2: drop occluders anchored on another display than the target
    // window. A window frame belongs to the display its origin lies on —
    // frames can straddle a seam, but the owning display decides where the
    // window lives. The target display is the origin display of `b`.
    let target_display = topology
        .display_containing(b.left, b.top)
        .map(|display| display.id);
    let applicable: Vec<ScreenWindowRect> = if topology.displays().is_empty() {
        occluders.to_vec()
    } else {
        occluders
            .iter()
            .filter(|occ| {
                occ.origin_display(topology).is_none()
                    || occ.origin_display(topology) == target_display
            })
            .cloned()
            .collect()
    };
    if applicable.is_empty() {
        return SuppressionDecision {
            visible_enough: true,
            visible_ratio: Some(1.0),
            reason: Visibility::Unoccluded,
        };
    }
    let ratio = visible_ratio(&applicable, &b);
    let visible_enough = ratio >= VISIBLE_RATIO_THRESHOLD;
    SuppressionDecision {
        visible_enough,
        visible_ratio: Some(ratio),
        reason: if visible_enough {
            Visibility::AboveThreshold { ratio }
        } else {
            Visibility::BelowThreshold { ratio }
        },
    }
}

/// Decides whether the browser window described by `bounds` is visible enough
/// on screen given the front-to-back window `stack`: it must be present in the
/// stack (or on top when bounds are unknown) and at least a quarter of its
/// area must be unoccluded (M65 T3: exact union ratio at the legacy 4-of-16
/// sample threshold).
#[must_use]
pub fn is_window_unobstructed_on_screen(
    stack: &[ScreenWindowRect],
    browser: &str,
    bounds: Option<WindowBounds>,
) -> bool {
    decide_suppression(stack, &DisplayTopology::default(), browser, bounds).visible_enough
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::DisplayInfo;

    fn rect(owner: &str, left: f64, top: f64, width: f64, height: f64) -> ScreenWindowRect {
        ScreenWindowRect {
            owner_low: owner.to_string(),
            left,
            top,
            width,
            height,
        }
    }

    #[test]
    fn test_2d_zorder_occlusion_split_vs_covered() {
        let stack = vec![
            rect("brave browser", 0.0, 25.0, 720.0, 875.0),
            rect("brave browser", 720.0, 25.0, 720.0, 875.0),
        ];
        assert!(is_window_unobstructed_on_screen(
            &stack,
            "brave",
            Some(WindowBounds {
                left: 720.0,
                top: 25.0,
                width: 720.0,
                height: 875.0
            })
        ));
        let mut covered_stack = vec![rect("zed", 700.0, 0.0, 800.0, 900.0)];
        covered_stack.extend(stack);
        assert!(!is_window_unobstructed_on_screen(
            &covered_stack,
            "brave",
            Some(WindowBounds {
                left: 720.0,
                top: 25.0,
                width: 720.0,
                height: 875.0
            })
        ));
    }

    /// M65 T3: the exact ratio replaces the grid — a 30 % cover stays
    /// visible where the coarse grid wavered, an 80 % cover is suppressed
    /// with the exact fraction in the reason.
    #[test]
    fn exact_ratio_improves_partial_occlusion_calls() {
        let target = WindowBounds {
            left: 0.0,
            top: 0.0,
            width: 1000.0,
            height: 1000.0,
        };
        // 30 % cover: clearly visible.
        let stack = vec![
            rect("preview", 0.0, 0.0, 1000.0, 300.0),
            rect("brave", 0.0, 0.0, 1000.0, 1000.0),
        ];
        let decision =
            decide_suppression(&stack, &DisplayTopology::default(), "brave", Some(target));
        let Visibility::AboveThreshold { ratio } = decision.reason.clone() else {
            panic!("expected AboveThreshold, got {:?}", decision.reason);
        };
        assert!((ratio - 0.7).abs() < 1e-9, "exact fraction, got {ratio}");
        // 80 % cover: suppressed, exact ratio in the reason (the legacy
        // grid scored 8/16 = 0.5 and called this visible).
        let stack = vec![
            rect("preview", 0.0, 0.0, 1000.0, 800.0),
            rect("brave", 0.0, 0.0, 1000.0, 1000.0),
        ];
        let decision =
            decide_suppression(&stack, &DisplayTopology::default(), "brave", Some(target));
        assert!(!decision.visible_enough);
        let Visibility::BelowThreshold { ratio } = decision.reason else {
            panic!("expected BelowThreshold, got {:?}", decision.reason);
        };
        assert!((ratio - 0.2).abs() < 1e-9, "exact fraction, got {ratio}");
    }

    /// M65 T2 ("Why this matters"): an occluder anchored on another
    /// display can no longer suppress a window on this one.
    #[test]
    fn cross_display_occluder_is_ignored() {
        let topology = DisplayTopology::new(vec![
            DisplayInfo {
                id: 1,
                bounds: WindowBounds {
                    left: 0.0,
                    top: 0.0,
                    width: 1920.0,
                    height: 1080.0,
                },
                scale_factor: 1.0,
            },
            DisplayInfo {
                id: 2,
                bounds: WindowBounds {
                    left: 1920.0,
                    top: 0.0,
                    width: 1920.0,
                    height: 1080.0,
                },
                scale_factor: 1.0,
            },
        ]);
        let target = WindowBounds {
            left: 2000.0,
            top: 100.0,
            width: 1000.0,
            height: 800.0,
        };
        // Anchored on display 1 (origin at x=1900 < 1920) but stretching
        // across the seam over the target: without the topology this rect
        // covered the window completely and suppressed the notification.
        let seam_anchored = rect("finder", 1900.0, 100.0, 1300.0, 800.0);
        let target_win = rect("brave", 2000.0, 100.0, 1000.0, 800.0);
        let stack = vec![seam_anchored, target_win];
        let blind = decide_suppression(&stack, &DisplayTopology::default(), "brave", Some(target));
        assert!(!blind.visible_enough, "legacy: seam occluder suppresses");
        let decision = decide_suppression(&stack, &topology, "brave", Some(target));
        assert_eq!(
            decision.reason,
            Visibility::Unoccluded,
            "M65: the other-display occluder is ignored"
        );
        assert_eq!(decision.visible_ratio, Some(1.0));
    }

    /// M65 A1: a recorded two-display scenario — the target window on the
    /// left (negative-origin) display, partially covered by a same-display
    /// window — decides from the same-display occluder only.
    #[test]
    fn recorded_multi_display_scenario_suppresses_on_same_display_cover() {
        let topology = DisplayTopology::new(vec![
            DisplayInfo {
                id: 1,
                bounds: WindowBounds {
                    left: 0.0,
                    top: 0.0,
                    width: 1512.0,
                    height: 982.0,
                },
                scale_factor: 2.0,
            },
            DisplayInfo {
                id: 2,
                bounds: WindowBounds {
                    left: -1512.0,
                    top: -160.0,
                    width: 1512.0,
                    height: 982.0,
                },
                scale_factor: 2.0,
            },
        ]);
        let target = WindowBounds {
            left: -1400.0,
            top: 100.0,
            width: 1000.0,
            height: 800.0,
        };
        let stack = vec![
            rect("mail", -1400.0, 100.0, 1000.0, 700.0),
            rect("brave", -1400.0, 100.0, 1000.0, 800.0),
        ];
        let decision = decide_suppression(&stack, &topology, "brave", Some(target));
        assert!(!decision.visible_enough);
        assert_eq!(decision.reason, Visibility::BelowThreshold { ratio: 0.125 });
    }

    /// The legacy non-bounds paths keep their recorded behavior.
    #[test]
    fn unknown_bounds_keep_on_top_semantics() {
        let stack = vec![rect("arc", 0.0, 0.0, 800.0, 600.0)];
        let decision = decide_suppression(&stack, &DisplayTopology::default(), "arc", None);
        assert!(decision.visible_enough);
        assert_eq!(decision.reason, Visibility::TargetOnTop);
        let decision = decide_suppression(&stack, &DisplayTopology::default(), "brave", None);
        assert!(!decision.visible_enough);
        assert_eq!(decision.reason, Visibility::OtherAppOnTop);
        let empty: Vec<ScreenWindowRect> = Vec::new();
        let decision = decide_suppression(&empty, &DisplayTopology::default(), "brave", None);
        assert!(decision.visible_enough);
        assert_eq!(decision.reason, Visibility::EmptyStack);
    }

    /// The ratio stays in [0, 1] and never double-counts overlapping
    /// occluders.
    #[test]
    fn union_ratio_does_not_double_count_overlaps() {
        let target = WindowBounds {
            left: 0.0,
            top: 0.0,
            width: 100.0,
            height: 100.0,
        };
        // Two occluders overlapping in a 50×50 corner: the union covers
        // 7500, not 10000.
        let stack = vec![
            rect("a", 0.0, 0.0, 100.0, 50.0),
            rect("b", 0.0, 0.0, 50.0, 100.0),
            rect("brave", 0.0, 0.0, 100.0, 100.0),
        ];
        let decision =
            decide_suppression(&stack, &DisplayTopology::default(), "brave", Some(target));
        assert_eq!(decision.visible_ratio, Some(0.25));
    }
}
