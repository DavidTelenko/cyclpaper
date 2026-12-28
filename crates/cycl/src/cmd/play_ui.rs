//! Minimal software-rendered hover cogwheel and settings overlay for `cycl play`.
//!
//! Renders directly onto the `softbuffer` ARGB32 framebuffer (`0xAARRGGBB`) so the preview
//! window needs no extra GUI toolkit dependencies.

use cycl_core::pack::ClockTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Interactive controls inside the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTarget {
    Cogwheel,
    PlayPause,
    CycleBlend,
    VariantBlend,
    TimeSlider,
    TimeLive,
    PrevVariant,
    NextVariant,
    PanelBody,
}

/// Snapshot of player state rendered by the overlay.
pub struct UiState<'a> {
    pub paused: bool,
    pub cycle_blend: bool,
    pub variant_blend: bool,
    pub is_pack: bool,
    pub has_schedule: bool,
    pub clock: ClockTime,
    pub live_clock: bool,
    pub variant_label: &'a str,
    pub panel_open: bool,
    pub show_cog: bool,
    pub cursor: Option<(i32, i32)>,
}

/// Computed rectangles for both drawing and hit-testing (single source of truth).
#[derive(Debug, Clone)]
pub struct UiLayout {
    pub cog: Rect,
    pub panel: Rect,
    pub play_pause: Rect,
    pub cycle_blend: Rect,
    pub variant_blend: Option<Rect>,
    pub time_live: Option<Rect>,
    pub time_slider: Option<Rect>,
    pub prev_variant: Option<Rect>,
    pub next_variant: Option<Rect>,
    pub variant_label_rect: Option<Rect>,
}

impl UiLayout {
    pub fn compute(dw: i32, dh: i32, is_pack: bool, has_schedule: bool) -> Self {
        let margin = 10;
        let cog_size = 28;
        let cog = Rect::new((dw - cog_size - margin).max(0), margin, cog_size, cog_size);

        let panel_w = 244.min((dw - 2 * margin).max(160));
        let pad = 10;
        let row_h = 24;
        let gap = 8;

        let panel_x = (dw - panel_w - margin).max(margin);
        let panel_y = cog.y + cog.h + 6;
        let inner_x = panel_x + pad;
        let inner_w = panel_w - 2 * pad;
        let mut y = panel_y + pad;

        let play_pause = Rect::new(inner_x, y, inner_w, row_h);
        y += row_h + gap;

        let toggle_w = 54;
        let cycle_blend = Rect::new(inner_x + inner_w - toggle_w, y, toggle_w, row_h);
        y += row_h + gap;

        let variant_blend = if is_pack {
            let r = Rect::new(inner_x + inner_w - toggle_w, y, toggle_w, row_h);
            y += row_h + gap;
            Some(r)
        } else {
            None
        };

        let (time_live, time_slider) = if has_schedule {
            let live_btn = Rect::new(inner_x + inner_w - 58, y, 58, 20);
            y += 22;
            let slider = Rect::new(inner_x, y, inner_w, 20);
            y += 20 + gap;
            (Some(live_btn), Some(slider))
        } else {
            (None, None)
        };

        let (prev_variant, next_variant, variant_label_rect) = if is_pack {
            let btn_w = 26;
            let prev = Rect::new(inner_x, y, btn_w, row_h);
            let next = Rect::new(inner_x + inner_w - btn_w, y, btn_w, row_h);
            let label = Rect::new(
                inner_x + btn_w + 4,
                y,
                (inner_w - 2 * btn_w - 8).max(10),
                row_h,
            );
            y += row_h + pad;
            (Some(prev), Some(next), Some(label))
        } else {
            y += pad - gap;
            (None, None, None)
        };

        let panel_h = (y - panel_y).min((dh - panel_y - margin).max(40));
        let panel = Rect::new(panel_x, panel_y, panel_w, panel_h);

        Self {
            cog,
            panel,
            play_pause,
            cycle_blend,
            variant_blend,
            time_live,
            time_slider,
            prev_variant,
            next_variant,
            variant_label_rect,
        }
    }

    pub fn hit_test(
        &self,
        px: i32,
        py: i32,
        show_cog: bool,
        panel_open: bool,
    ) -> Option<HitTarget> {
        if show_cog && self.cog.contains(px, py) {
            return Some(HitTarget::Cogwheel);
        }
        if !panel_open {
            return None;
        }
        if self.play_pause.contains(px, py) {
            return Some(HitTarget::PlayPause);
        }
        if self.cycle_blend.contains(px, py) {
            return Some(HitTarget::CycleBlend);
        }
        if self.variant_blend.is_some_and(|r| r.contains(px, py)) {
            return Some(HitTarget::VariantBlend);
        }
        if self.time_live.is_some_and(|r| r.contains(px, py)) {
            return Some(HitTarget::TimeLive);
        }
        if self.time_slider.is_some_and(|r| r.contains(px, py)) {
            return Some(HitTarget::TimeSlider);
        }
        if self.prev_variant.is_some_and(|r| r.contains(px, py)) {
            return Some(HitTarget::PrevVariant);
        }
        if self.next_variant.is_some_and(|r| r.contains(px, py)) {
            return Some(HitTarget::NextVariant);
        }
        if self.panel.contains(px, py) {
            return Some(HitTarget::PanelBody);
        }
        None
    }

    /// Maps a cursor X coordinate onto a 24h `ClockTime` along the time slider.
    pub fn slider_time(&self, px: i32) -> Option<ClockTime> {
        let r = self.time_slider?;
        let pad = 6;
        let track_x = r.x + pad;
        let track_w = (r.w - 2 * pad).max(1);
        let frac = ((px - track_x) as f64 / track_w as f64).clamp(0.0, 1.0);
        // Clamp to 23:59 so dragging to the far right doesn't wrap back to 00:00.
        let secs = (frac * f64::from(ClockTime::SECONDS_PER_DAY - 60)).round() as u32;
        Some(ClockTime::from_seconds(secs))
    }
}

/// Draws the hover cogwheel and (when open) the settings panel onto `buf`.
pub fn draw_overlay(buf: &mut [u32], dw: usize, dh: usize, state: &UiState<'_>) -> UiLayout {
    let layout = UiLayout::compute(dw as i32, dh as i32, state.is_pack, state.has_schedule);
    if !state.show_cog && !state.panel_open {
        return layout;
    }

    let hovered = |r: Rect| state.cursor.is_some_and(|(x, y)| r.contains(x, y));

    // Cogwheel button.
    let cog_bg = if state.panel_open {
        [45, 95, 190, 225]
    } else if hovered(layout.cog) {
        [36, 44, 58, 225]
    } else {
        [20, 24, 32, 185]
    };
    fill_rounded_rect(buf, dw, dh, layout.cog, 6, cog_bg);
    stroke_rect(buf, dw, dh, layout.cog, [255, 255, 255, 65]);
    draw_cogwheel(
        buf,
        dw,
        dh,
        layout.cog.x + layout.cog.w / 2,
        layout.cog.y + layout.cog.h / 2,
        [238, 242, 248, 255],
    );

    if !state.panel_open {
        return layout;
    }

    // Panel backdrop.
    fill_rounded_rect(buf, dw, dh, layout.panel, 8, [18, 22, 30, 222]);
    stroke_rect(buf, dw, dh, layout.panel, [255, 255, 255, 55]);

    let label_x = layout.panel.x + 10;
    let text_color = [235, 240, 248, 255];
    let muted_color = [170, 180, 198, 255];

    // Play / Pause button.
    let play_bg = if hovered(layout.play_pause) {
        [62, 120, 225, 235]
    } else {
        [44, 92, 185, 225]
    };
    fill_rounded_rect(buf, dw, dh, layout.play_pause, 5, play_bg);
    let play_label = if state.paused { "PLAY" } else { "PAUSE" };
    draw_text_centered(buf, dw, dh, layout.play_pause, play_label, text_color);

    // Cycle Blend toggle row.
    draw_text(
        buf,
        dw,
        dh,
        label_x,
        layout.cycle_blend.y + (layout.cycle_blend.h - 7) / 2,
        "CYCLE BLEND",
        text_color,
    );
    draw_toggle(
        buf,
        dw,
        dh,
        layout.cycle_blend,
        state.cycle_blend,
        hovered(layout.cycle_blend),
    );

    // Variant Blend toggle row.
    if let Some(r) = layout.variant_blend {
        draw_text(
            buf,
            dw,
            dh,
            label_x,
            r.y + (r.h - 7) / 2,
            "VARIANT BLEND",
            text_color,
        );
        draw_toggle(buf, dw, dh, r, state.variant_blend, hovered(r));
    }

    // Time of Day slider.
    if let (Some(live_r), Some(slider_r)) = (layout.time_live, layout.time_slider) {
        let clock_text = format!(
            "TIME  {:02}:{:02}",
            state.clock.seconds() / 3600,
            state.clock.seconds() / 60 % 60
        );
        draw_text(buf, dw, dh, label_x, live_r.y + 6, &clock_text, text_color);
        let live_bg = if state.live_clock {
            [38, 130, 95, 225]
        } else if hovered(live_r) {
            [56, 66, 84, 225]
        } else {
            [40, 48, 62, 210]
        };
        fill_rounded_rect(buf, dw, dh, live_r, 4, live_bg);
        draw_text_centered(
            buf,
            dw,
            dh,
            live_r,
            if state.live_clock { "LIVE" } else { "SET" },
            text_color,
        );

        // Slider track.
        let pad = 6;
        let track_x = slider_r.x + pad;
        let track_w = (slider_r.w - 2 * pad).max(1);
        let track_y = slider_r.y + slider_r.h / 2 - 2;
        fill_rounded_rect(
            buf,
            dw,
            dh,
            Rect::new(track_x, track_y, track_w, 4),
            2,
            [62, 72, 90, 230],
        );
        let frac = (f64::from(state.clock.seconds()) / f64::from(ClockTime::SECONDS_PER_DAY - 1))
            .clamp(0.0, 1.0);
        let fill_w = (frac * track_w as f64).round() as i32;
        if fill_w > 0 {
            fill_rounded_rect(
                buf,
                dw,
                dh,
                Rect::new(track_x, track_y, fill_w, 4),
                2,
                [66, 145, 245, 245],
            );
        }
        let thumb_x = track_x + fill_w - 5;
        let thumb_y = slider_r.y + slider_r.h / 2 - 6;
        let thumb_col = if hovered(slider_r) {
            [255, 255, 255, 255]
        } else {
            [220, 232, 250, 255]
        };
        fill_rounded_rect(
            buf,
            dw,
            dh,
            Rect::new(thumb_x, thumb_y, 10, 12),
            4,
            thumb_col,
        );
    }

    // Variant switcher row.
    if let (Some(prev), Some(next), Some(lbl)) = (
        layout.prev_variant,
        layout.next_variant,
        layout.variant_label_rect,
    ) {
        for (r, sym) in [(prev, "<"), (next, ">")] {
            let bg = if hovered(r) {
                [62, 74, 96, 235]
            } else {
                [40, 48, 62, 215]
            };
            fill_rounded_rect(buf, dw, dh, r, 4, bg);
            draw_text_centered(buf, dw, dh, r, sym, text_color);
        }
        fill_rounded_rect(buf, dw, dh, lbl, 4, [28, 34, 46, 190]);
        let max_chars = ((lbl.w - 8) / 6).max(1) as usize;
        let clipped: String = state.variant_label.chars().take(max_chars).collect();
        draw_text_centered(buf, dw, dh, lbl, &clipped.to_ascii_uppercase(), muted_color);
    }

    layout
}

fn draw_toggle(buf: &mut [u32], dw: usize, dh: usize, r: Rect, on: bool, hover: bool) {
    let bg = match (on, hover) {
        (true, true) => [72, 152, 250, 245],
        (true, false) => [50, 128, 230, 235],
        (false, true) => [68, 78, 96, 230],
        (false, false) => [44, 52, 66, 215],
    };
    fill_rounded_rect(buf, dw, dh, r, 5, bg);
    draw_text_centered(
        buf,
        dw,
        dh,
        r,
        if on { "ON" } else { "OFF" },
        [242, 246, 252, 255],
    );
}

#[inline]
fn blend_px(dst: u32, [r, g, b, a]: [u8; 4]) -> u32 {
    if a == 255 {
        return u32::from_be_bytes([255, r, g, b]);
    }
    if a == 0 {
        return dst;
    }
    let a = u32::from(a);
    let inv = 255 - a;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;
    let or = (u32::from(r) * a + dr * inv) / 255;
    let og = (u32::from(g) * a + dg * inv) / 255;
    let ob = (u32::from(b) * a + db * inv) / 255;
    0xFF00_0000 | (or << 16) | (og << 8) | ob
}

fn put_px(buf: &mut [u32], dw: usize, dh: usize, x: i32, y: i32, color: [u8; 4]) {
    if x >= 0 && y >= 0 && (x as usize) < dw && (y as usize) < dh {
        let idx = y as usize * dw + x as usize;
        buf[idx] = blend_px(buf[idx], color);
    }
}

fn fill_rounded_rect(buf: &mut [u32], dw: usize, dh: usize, r: Rect, radius: i32, color: [u8; 4]) {
    let x0 = r.x.max(0);
    let y0 = r.y.max(0);
    let x1 = (r.x + r.w).min(dw as i32);
    let y1 = (r.y + r.h).min(dh as i32);
    let rad = radius.min(r.w / 2).min(r.h / 2);
    for y in y0..y1 {
        let dy = if y < r.y + rad {
            r.y + rad - y
        } else if y >= r.y + r.h - rad {
            y - (r.y + r.h - rad - 1)
        } else {
            0
        };
        for x in x0..x1 {
            let dx = if x < r.x + rad {
                r.x + rad - x
            } else if x >= r.x + r.w - rad {
                x - (r.x + r.w - rad - 1)
            } else {
                0
            };
            if dy == 0 || dx == 0 || dx * dx + dy * dy <= rad * rad {
                let idx = y as usize * dw + x as usize;
                buf[idx] = blend_px(buf[idx], color);
            }
        }
    }
}

fn stroke_rect(buf: &mut [u32], dw: usize, dh: usize, r: Rect, color: [u8; 4]) {
    for x in r.x..r.x + r.w {
        put_px(buf, dw, dh, x, r.y, color);
        put_px(buf, dw, dh, x, r.y + r.h - 1, color);
    }
    for y in r.y + 1..r.y + r.h - 1 {
        put_px(buf, dw, dh, r.x, y, color);
        put_px(buf, dw, dh, r.x + r.w - 1, y, color);
    }
}

/// Draws a crisp 8-tooth cogwheel centered at `(cx, cy)`.
fn draw_cogwheel(buf: &mut [u32], dw: usize, dh: usize, cx: i32, cy: i32, color: [u8; 4]) {
    for dy in -9i32..=9 {
        for dx in -9i32..=9 {
            let r2 = dx * dx + dy * dy;
            // Inner ring (radius 3.2..6.2) with center hole.
            let on_ring = (10..=38).contains(&r2);
            // 8 teeth at cardinal & diagonal axes (radius 6..9).
            let on_tooth = if (36..=76).contains(&r2) {
                let ax = dx.abs();
                let ay = dy.abs();
                let cardinal = ax <= 1 || ay <= 1;
                let diagonal = (ax - ay).abs() <= 1;
                cardinal || diagonal
            } else {
                false
            };
            if on_ring || on_tooth {
                put_px(buf, dw, dh, cx + dx, cy + dy, color);
            }
        }
    }
}

fn draw_text_centered(buf: &mut [u32], dw: usize, dh: usize, r: Rect, text: &str, color: [u8; 4]) {
    let text_w = (text.len() as i32 * 6 - 1).max(0);
    let x = r.x + (r.w - text_w) / 2;
    let y = r.y + (r.h - 7) / 2;
    draw_text(buf, dw, dh, x, y, text, color);
}

fn draw_text(
    buf: &mut [u32],
    dw: usize,
    dh: usize,
    mut x: i32,
    y: i32,
    text: &str,
    color: [u8; 4],
) {
    for ch in text.chars() {
        let glyph = glyph_5x7(ch.to_ascii_uppercase());
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..5 {
                if (bits >> (4 - col)) & 1 != 0 {
                    put_px(buf, dw, dh, x + col, y + row as i32, color);
                }
            }
        }
        x += 6;
    }
}

/// Minimal 5×7 bitmap font for uppercase ASCII, digits and UI symbols.
fn glyph_5x7(c: char) -> [u8; 7] {
    match c {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        _ => [0x00; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_and_slider_mapping() {
        let layout = UiLayout::compute(640, 480, true, true);
        assert_eq!(
            layout.hit_test(layout.cog.x + 5, layout.cog.y + 5, true, false),
            Some(HitTarget::Cogwheel)
        );
        assert_eq!(
            layout.hit_test(
                layout.play_pause.x + 5,
                layout.play_pause.y + 5,
                true,
                false
            ),
            None
        );
        assert_eq!(
            layout.hit_test(layout.play_pause.x + 5, layout.play_pause.y + 5, true, true),
            Some(HitTarget::PlayPause)
        );
        let slider = layout.time_slider.unwrap();
        assert_eq!(layout.slider_time(slider.x).unwrap().seconds(), 0);
        let mid = layout
            .slider_time(slider.x + slider.w / 2)
            .unwrap()
            .seconds();
        assert!((mid as i32 - 12 * 3600).abs() <= 120, "mid={mid}");
        assert_eq!(
            layout.slider_time(slider.x + slider.w).unwrap().seconds(),
            ClockTime::SECONDS_PER_DAY - 60
        );
    }
}
