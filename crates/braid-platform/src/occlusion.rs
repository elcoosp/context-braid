//! Window-occlusion geometry: pure 2D z-order math shared by the macOS
//! CoreGraphics capture and (from M2) the deterministic fake platform.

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

/// Decides whether the browser window described by `bounds` is visible enough
/// on screen given the front-to-back window `stack`: it must be present in the
/// stack (or on top when bounds are unknown) and at least a quarter of its
/// 4x4 sample grid must be unoccluded.
#[must_use]
pub fn is_window_unobstructed_on_screen(
    stack: &[ScreenWindowRect],
    browser: &str,
    bounds: Option<WindowBounds>,
) -> bool {
    if stack.is_empty() {
        return true;
    }
    let browser_low = browser.to_lowercase();
    let Some(b) = bounds else {
        return stack
            .first()
            .is_some_and(|top| top.owner_low.contains(&browser_low));
    };
    if b.width <= 40.0 || b.height <= 40.0 {
        return false;
    }
    let Some(win_idx) = stack.iter().position(|w| {
        w.owner_low.contains(&browser_low)
            && (w.left - b.left).abs() <= 24.0
            && (w.top - b.top).abs() <= 24.0
            && (w.width - b.width).abs() <= 32.0
            && (w.height - b.height).abs() <= 32.0
    }) else {
        return false;
    };
    let occluders = &stack[..win_idx];
    if occluders.is_empty() {
        return true;
    }
    let mut visible_samples = 0u8;
    for gx in 0..4u8 {
        let px = b.left + b.width * (f64::from(gx) + 0.5) / 4.0;
        for gy in 0..4u8 {
            let py = b.top + b.height * (f64::from(gy) + 0.5) / 4.0;
            let occluded = occluders.iter().any(|occ| {
                px >= occ.left
                    && px <= occ.left + occ.width
                    && py >= occ.top
                    && py <= occ.top + occ.height
            });
            if !occluded {
                visible_samples += 1;
            }
        }
    }
    visible_samples >= 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_2d_zorder_occlusion_split_vs_covered() {
        let stack = vec![
            ScreenWindowRect {
                owner_low: "brave browser".into(),
                left: 0.0,
                top: 25.0,
                width: 720.0,
                height: 875.0,
            },
            ScreenWindowRect {
                owner_low: "brave browser".into(),
                left: 720.0,
                top: 25.0,
                width: 720.0,
                height: 875.0,
            },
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
        let mut covered_stack = vec![ScreenWindowRect {
            owner_low: "zed".into(),
            left: 700.0,
            top: 0.0,
            width: 800.0,
            height: 900.0,
        }];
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
}
