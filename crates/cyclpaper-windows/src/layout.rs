//! Safe, platform-free monitor geometry, fullscreen occlusion, and frame pacing helpers.

#![cfg_attr(not(windows), allow(dead_code))]

/// Axis-aligned integer rectangle in physical pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn width(self) -> u32 {
        (self.right - self.left).max(0) as u32
    }

    pub fn height(self) -> u32 {
        (self.bottom - self.top).max(0) as u32
    }

    pub fn is_empty(self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    /// Returns `true` when `self` completely covers `target` (e.g. a fullscreen window covering a
    /// monitor).
    pub fn covers(self, target: Self) -> bool {
        !target.is_empty()
            && self.left <= target.left
            && self.top <= target.top
            && self.right >= target.right
            && self.bottom >= target.bottom
    }
}

/// Returns `true` if `monitor` is completely covered by `foreground`.
pub fn monitor_occluded(monitor: Rect, foreground: Option<Rect>) -> bool {
    foreground.is_some_and(|fg| fg.covers(monitor))
}

/// Returns `true` when at least one monitor exists and every monitor is covered by `foreground`.
pub fn all_monitors_occluded(monitors: &[Rect], foreground: Option<Rect>) -> bool {
    !monitors.is_empty() && monitors.iter().all(|&m| monitor_occluded(m, foreground))
}

/// Computes the event-loop wait timeout in milliseconds for the next tick.
///
/// When paused or waiting for a scene to be loaded via IPC, sleeps in 100 ms intervals (IPC
/// messages still wake the loop immediately via `PostMessageW`).
pub fn frame_wait_ms(fps_cap: u32, paused: bool, has_scene: bool) -> u32 {
    if paused || !has_scene {
        return 100;
    }
    let ms = (1000.0 / f64::from(fps_cap.max(1))).round() as u32;
    ms.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_dimensions_handle_negative_and_empty_bounds() {
        // Secondary monitor positioned to the left of the primary monitor has negative `left`.
        let left_mon = Rect::new(-1920, 0, 0, 1080);
        let primary = Rect::new(0, 0, 2560, 1440);
        let empty = Rect::new(10, 10, 10, 20);
        assert_eq!(left_mon.width(), 1920);
        assert_eq!(left_mon.height(), 1080);
        assert!(!left_mon.is_empty());
        assert_eq!(primary.width(), 2560);
        assert_eq!(primary.height(), 1440);
        assert!(empty.is_empty());
        assert_eq!(empty.width(), 0);
    }

    #[test]
    fn occlusion_detects_fullscreen_coverage() {
        let m1 = Rect::new(0, 0, 1920, 1080);
        let m2 = Rect::new(1920, 0, 3840, 1080);

        // Single monitor covered by borderless fullscreen window.
        assert!(all_monitors_occluded(
            &[m1],
            Some(Rect::new(0, 0, 1920, 1080))
        ));
        // Windowed app does not cover monitor.
        assert!(!all_monitors_occluded(
            &[m1],
            Some(Rect::new(100, 100, 1280, 720))
        ));
        // No foreground window.
        assert!(!all_monitors_occluded(&[m1], None));
        // Empty monitor list is never occluded.
        assert!(!all_monitors_occluded(&[], Some(m1)));

        // Multi-monitor: fullscreen on m1 occludes m1 only, not all monitors.
        assert!(monitor_occluded(m1, Some(m1)));
        assert!(!monitor_occluded(m2, Some(m1)));
        assert!(!all_monitors_occluded(&[m1, m2], Some(m1)));

        // Spanning window covers both monitors.
        assert!(all_monitors_occluded(
            &[m1, m2],
            Some(Rect::new(0, 0, 3840, 1080))
        ));
    }

    #[test]
    fn frame_wait_paces_active_and_idles_paused() {
        assert_eq!(frame_wait_ms(60, false, true), 17);
        assert_eq!(frame_wait_ms(30, false, true), 33);
        assert_eq!(frame_wait_ms(0, false, true), 1000);
        assert_eq!(frame_wait_ms(60, true, true), 100);
        assert_eq!(frame_wait_ms(60, false, false), 100);
    }
}
