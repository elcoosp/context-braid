//! Display topology and window-geometry model (M65, `docs/milestones/M65.md`):
//! where each window lives — display, backing scale, Space residency — so
//! the "go to" vs "bring here" actions and the occlusion suppression make
//! multi-display, mixed-scale and other-Space situations correct.
//!
//! Plan contracts pinned here, quoted for plan-fidelity:
//!
//! - **M65 T2** — "Add display topology change handling and
//!   coordinate-system conversion tests (Retina, negative origins, mixed
//!   scale)."
//! - **M65 T1** — on-screen membership plus the AX frame approximate Space
//!   residency; the private `kCGWindowWorkspace` is not used, so residency
//!   stays an honest approximation with its constraints documented.
//! - **M65 A2** — "Display hot-plug does not crash or leak" —
//!   [`topology_change`] is a total function over borrowed slices.
//!
//! Everything here is pure math over borrowed data (INV-01): no platform
//! calls, no allocation beyond the returned values.

use braid_model::WindowBounds;

/// One display of the topology: its global-space frame and backing scale.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayInfo {
    /// Stable display id (`CGDirectDisplayID` on macOS).
    pub id: u64,
    /// Global-space frame (points). Origins may be negative for displays
    /// left of / above the main display.
    pub bounds: WindowBounds,
    /// Backing scale factor (2.0 Retina, 1.0 plain; mixed-topology safe).
    pub scale_factor: f64,
}

/// The display topology: the frames every global-space coordinate can be
/// resolved against. An empty topology means "unknown" (INV-15) — every
/// consumer degrades to single-display math instead of guessing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DisplayTopology {
    displays: Vec<DisplayInfo>,
}

impl DisplayTopology {
    /// Builds a topology from the platform's display list, widest-area
    /// first for a stable containment order.
    #[must_use]
    pub fn new(mut displays: Vec<DisplayInfo>) -> Self {
        displays.sort_by(|a, b| {
            b.bounds
                .width
                .mul_add(b.bounds.height, 0.0)
                .partial_cmp(&a.bounds.width.mul_add(a.bounds.height, 0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Self { displays }
    }

    /// The displays, widest-area first.
    #[must_use]
    pub fn displays(&self) -> &[DisplayInfo] {
        &self.displays
    }

    /// The display whose frame contains the global point. Overlaps resolve
    /// to the larger display (menu-bar seams, mirrored corners).
    #[must_use]
    pub fn display_containing(&self, x: f64, y: f64) -> Option<&DisplayInfo> {
        self.displays.iter().find(|display| {
            let b = display.bounds;
            x >= b.left && x < b.left + b.width && y >= b.top && y < b.top + b.height
        })
    }

    /// Converts a global point to the owning display's backing pixels
    /// (M65 T2: Retina, negative origins, mixed scale). The point must lie
    /// inside a display; points in no display answer `None`.
    #[must_use]
    pub fn to_backing_pixels(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let display = self.display_containing(x, y)?;
        let b = display.bounds;
        let local_x = x - b.left;
        let local_y = y - b.top;
        Some((
            local_x * display.scale_factor,
            local_y * display.scale_factor,
        ))
    }
}

/// What a hot-plug changed between two topologies (M65 T2/A2): a total,
/// allocation-light diff that can never panic, whatever the platform
/// reports mid-transition.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TopologyChange {
    /// Display ids present in `new` but not in `old`.
    pub added: Vec<u64>,
    /// Display ids present in `old` but not in `new`.
    pub removed: Vec<u64>,
    /// Display ids whose frame changed (moved or resized).
    pub resized: Vec<u64>,
}

/// Computes the hot-plug diff between the previous and current display
/// lists (M65 T2/A2). Total: duplicates, zero-size frames or an empty
/// either side all yield a well-formed answer.
#[must_use]
pub fn topology_change(old: &[DisplayInfo], new: &[DisplayInfo]) -> TopologyChange {
    let mut change = TopologyChange::default();
    for candidate in new {
        match old.iter().find(|previous| previous.id == candidate.id) {
            None => change.added.push(candidate.id),
            Some(previous) if previous.bounds != candidate.bounds => {
                change.resized.push(candidate.id);
            }
            Some(_) => {}
        }
    }
    for previous in old {
        if !new.iter().any(|candidate| candidate.id == previous.id) {
            change.removed.push(previous.id);
        }
    }
    change
}

/// Approximate Space residency of one window (M65 T1). Sources: the
/// CoreGraphics on-screen membership plus, when Accessibility is granted,
/// the window's AX frame. The private `kCGWindowWorkspace` is deliberately
/// not used — the constraints this forces are:
///
/// - `OnScreen` is exact (CG reports it directly).
/// - Off-screen windows cannot be split into "minimized", "hidden" and
///   "living on another Space" from CG alone; the AX frame only proves the
///   window still exists with geometry. Consumers must treat every
///   `OffScreen` as one bucket and keep the honest-state wording of the
///   UI (INV-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceResidency {
    /// The window is in the on-screen CG list.
    OnScreen,
    /// The window is not on screen: minimized, hidden, or on another
    /// Space. `ax_frame_present` says whether AX could still see the
    /// window's geometry.
    OffScreen { ax_frame_present: bool },
}

/// Classifies one window's residency from its CG on-screen membership and
/// AX-frame presence (M65 T1).
#[must_use]
pub fn residency_of(on_screen: bool, ax_frame_present: bool) -> SpaceResidency {
    if on_screen {
        SpaceResidency::OnScreen
    } else {
        SpaceResidency::OffScreen { ax_frame_present }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M65 T2: the three-display recorded topology — main at the origin,
    /// a display left of it (negative origin) and a Retina display right
    /// of it — resolves containment correctly at seams and corners.
    #[test]
    fn display_containment_handles_negative_origins_and_mixed_scale() {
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
                    left: -1512.0,
                    top: -320.0,
                    width: 1512.0,
                    height: 982.0,
                },
                scale_factor: 2.0,
            },
            DisplayInfo {
                id: 3,
                bounds: WindowBounds {
                    left: 1920.0,
                    top: 0.0,
                    width: 2560.0,
                    height: 1440.0,
                },
                scale_factor: 2.0,
            },
        ]);
        assert_eq!(
            topology.display_containing(-100.0, 100.0).map(|d| d.id),
            Some(2),
            "negative-origin display owns its points"
        );
        assert_eq!(
            topology.display_containing(960.0, 540.0).map(|d| d.id),
            Some(1),
            "main display owns its points"
        );
        assert_eq!(
            topology.display_containing(1920.0, 0.0).map(|d| d.id),
            Some(3),
            "right display owns its left seam (exclusive upper edges)"
        );
        assert_eq!(topology.display_containing(5000.0, 100.0), None);
    }

    /// M65 T2: Retina and mixed-scale conversions — a 2× display maps the
    /// same global span to twice the backing pixels, negative origins are
    /// subtracted before scaling.
    #[test]
    fn backing_pixel_conversion_covers_retina_and_mixed_scale() {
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
                    left: -1512.0,
                    top: -320.0,
                    width: 1512.0,
                    height: 982.0,
                },
                scale_factor: 2.0,
            },
        ]);
        assert_eq!(
            topology.to_backing_pixels(960.0, 540.0),
            Some((960.0, 540.0)),
            "1× display is identity"
        );
        assert_eq!(
            topology.to_backing_pixels(-100.0, -20.0),
            Some((2824.0, 600.0)),
            "Retina display scales after the negative-origin offset: \
             local (1412, 300) × 2"
        );
        assert_eq!(topology.to_backing_pixels(5000.0, 5.0), None);
    }

    /// M65 T2/A2: hot-plug diffs — a display added on the right, one
    /// removed, one moved: the change names exactly those ids, and both
    /// sides empty stay total (A2: no crash).
    #[test]
    fn topology_change_names_added_removed_and_resized() {
        let display = |id: u64, left: f64| DisplayInfo {
            id,
            bounds: WindowBounds {
                left,
                top: 0.0,
                width: 1000.0,
                height: 800.0,
            },
            scale_factor: 1.0,
        };
        let old = vec![display(1, 0.0), display(2, 1000.0)];
        let new = vec![display(1, 0.0), display(3, 1000.0), display(4, 2000.0)];
        let change = topology_change(&old, &new);
        assert_eq!(change.added, vec![3, 4]);
        assert_eq!(change.removed, vec![2]);
        assert_eq!(change.resized, Vec::<u64>::new());

        let moved = vec![display(1, 0.0), display(3, 1200.0)];
        let change = topology_change(&new, &moved);
        assert_eq!(change.resized, vec![3]);
        assert_eq!(change.removed, vec![4]);

        // A2 totals: empty either side, duplicate ids — every duplicate
        // finds its match, so the diff stays well-formed (no panic, no
        // phantom add/remove).
        assert_eq!(topology_change(&[], &new).added.len(), 3);
        assert_eq!(topology_change(&old, &[]).removed.len(), 2);
        let dup = vec![display(1, 0.0), display(1, 0.0)];
        let change = topology_change(&dup, &dup);
        assert_eq!(
            change.added.len() + change.removed.len() + change.resized.len(),
            0,
            "duplicates diff self-consistently without panic"
        );
    }

    /// M65 T1: residency classification — on-screen is exact, off-screen
    /// records the AX-frame evidence it has.
    #[test]
    fn residency_classifies_on_screen_and_off_screen() {
        assert_eq!(residency_of(true, false), SpaceResidency::OnScreen);
        assert_eq!(
            residency_of(false, true),
            SpaceResidency::OffScreen {
                ax_frame_present: true
            }
        );
        assert_eq!(
            residency_of(false, false),
            SpaceResidency::OffScreen {
                ax_frame_present: false
            }
        );
    }
}
