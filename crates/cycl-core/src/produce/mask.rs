//! Nearest-neighbor mask alignment, Euclidean RGB snapping, and morphological border cleanup.

use std::collections::BTreeMap;

use super::{MaskColor, ProduceConfig};

/// Classification of one mask pixel after snapping and cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskLabel {
    Static,
    Effect(usize),
    Unmapped,
}

/// Snapped semantic mask aligned to the target scene dimensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnappedMask {
    pub width: u32,
    pub height: u32,
    pub labels: Vec<MaskLabel>,
    /// Number of pixels still unmapped after morphological border cleanup.
    pub unmapped_count: usize,
    /// Up to 5 most frequent unmapped RGB colors `(rgb, pixel_count)`.
    pub unmapped_samples: Vec<([u8; 3], usize)>,
}

/// Resizes an RGB buffer strictly via nearest-neighbor sampling (never interpolating mask colors).
pub fn resize_nearest_rgb(
    src: &[[u8; 3]],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<[u8; 3]> {
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(dst_w as usize * dst_h as usize);
    let sw = u64::from(src_w);
    let sh = u64::from(src_h);
    let dw = u64::from(dst_w);
    let dh = u64::from(dst_h);
    for y in 0..dh {
        let sy = ((y * sh) / dh).min(sh - 1) as usize;
        let row_offset = sy * src_w as usize;
        for x in 0..dw {
            let sx = ((x * sw) / dw).min(sw - 1) as usize;
            out.push(src[row_offset + sx]);
        }
    }
    out
}

/// Snaps every RGB pixel of an aligned mask to the closest configured color within Euclidean
/// tolerance, then applies `config.defaults.erode_border` passes of morphological border cleanup
/// to strip anti-aliased AI/JPEG fringes without erasing real regions.
pub fn snap_mask(
    width: u32,
    height: u32,
    mask_rgb: &[[u8; 3]],
    config: &ProduceConfig,
) -> SnappedMask {
    let static_color = config.defaults.static_color;
    let static_tol_sq = u32::from(config.defaults.tolerance).pow(2);
    let effect_matchers: Vec<(usize, MaskColor, u32)> = config
        .effects
        .iter()
        .enumerate()
        .map(|(i, e)| (i, e.color, u32::from(config.effect_tolerance(i)).pow(2)))
        .collect();

    let mut labels = Vec::with_capacity(mask_rgb.len());
    for &rgb in mask_rgb {
        let mut best_label = MaskLabel::Unmapped;
        let mut best_dist = u32::MAX;

        let sd = static_color.dist_sq(rgb);
        if sd <= static_tol_sq {
            best_label = MaskLabel::Static;
            best_dist = sd;
        }

        for &(idx, color, tol_sq) in &effect_matchers {
            let d = color.dist_sq(rgb);
            if d <= tol_sq && d < best_dist {
                best_label = MaskLabel::Effect(idx);
                best_dist = d;
                if d == 0 {
                    break;
                }
            }
        }
        labels.push(best_label);
    }

    for _ in 0..config.defaults.erode_border {
        labels = cleanup_border_pass(width as usize, height as usize, &labels);
    }

    let mut unmapped_count = 0usize;
    let mut unmapped_hist: BTreeMap<[u8; 3], usize> = BTreeMap::new();
    for (&label, &rgb) in labels.iter().zip(mask_rgb) {
        if label == MaskLabel::Unmapped {
            unmapped_count += 1;
            *unmapped_hist.entry(rgb).or_insert(0) += 1;
        }
    }

    let mut samples: Vec<([u8; 3], usize)> = unmapped_hist.into_iter().collect();
    samples.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    samples.truncate(5);

    SnappedMask {
        width,
        height,
        labels,
        unmapped_count,
        unmapped_samples: samples,
    }
}

/// One pass of 1-px morphological cleanup:
/// 1. Absorbs 1-px transition `Unmapped` border fringes (8-adjacent to any mapped pixel) into
///    `Static`, while preserving interior pixels of genuinely unconfigured mask blocks.
/// 2. Erodes animated pixels that touch `Static` / `Unmapped` (pulling mask edges 1 px inside
///    clean silhouettes) and removes isolated 1-px animated speckles/ribbons (`< 3` matching
///    4-neighbors when touching another effect).
fn cleanup_border_pass(w: usize, h: usize, labels: &[MaskLabel]) -> Vec<MaskLabel> {
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let mut next = labels.to_vec();
    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            match labels[idx] {
                MaskLabel::Static => {}
                MaskLabel::Unmapped => {
                    // Absorb transition fringes that sit next to mapped pixels; interior pixels
                    // of a solid unconfigured region stay Unmapped so `--strict` catches them.
                    if has_mapped_8_neighbor(w, h, x, y, labels) {
                        next[idx] = MaskLabel::Static;
                    }
                }
                MaskLabel::Effect(e) => {
                    let (same4, touches_static_or_unmapped, touches_other_effect) =
                        inspect_4_neighbors(w, h, x, y, e, labels);
                    if touches_static_or_unmapped || (touches_other_effect && same4 < 3) {
                        next[idx] = MaskLabel::Static;
                    }
                }
            }
        }
    }
    next
}

fn has_mapped_8_neighbor(w: usize, h: usize, x: usize, y: usize, labels: &[MaskLabel]) -> bool {
    let y0 = y.saturating_sub(1);
    let y1 = (y + 1).min(h - 1);
    let x0 = x.saturating_sub(1);
    let x1 = (x + 1).min(w - 1);
    for ny in y0..=y1 {
        for nx in x0..=x1 {
            if (nx != x || ny != y) && labels[ny * w + nx] != MaskLabel::Unmapped {
                return true;
            }
        }
    }
    false
}

fn inspect_4_neighbors(
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    effect: usize,
    labels: &[MaskLabel],
) -> (u8, bool, bool) {
    let mut same4 = 0u8;
    let mut touches_static_or_unmapped = false;
    let mut touches_other_effect = false;

    let coords = [
        x.checked_sub(1).map(|nx| (nx, y)),
        (x + 1 < w).then_some((x + 1, y)),
        y.checked_sub(1).map(|ny| (x, ny)),
        (y + 1 < h).then_some((x, y + 1)),
    ];
    for coord in coords.into_iter().flatten() {
        match labels[coord.1 * w + coord.0] {
            MaskLabel::Effect(other) if other == effect => same4 += 1,
            MaskLabel::Effect(_) => touches_other_effect = true,
            MaskLabel::Static | MaskLabel::Unmapped => touches_static_or_unmapped = true,
        }
    }
    // Treat image edges as open (do not erode an effect that runs flush to the canvas border).
    let edge_missing = 4 - coords.into_iter().flatten().count() as u8;
    (
        same4 + edge_missing,
        touches_static_or_unmapped,
        touches_other_effect,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_neighbor_never_invents_interpolated_colors() {
        let a = MaskColor::WATERFALLS.rgb();
        let b = MaskColor::BLACK.rgb();
        let src = vec![a, b, a, b];
        let resized = resize_nearest_rgb(&src, 2, 2, 6, 4);
        assert_eq!(resized.len(), 24);
        assert!(resized.iter().all(|&c| c == a || c == b));
    }

    #[test]
    fn tolerance_snaps_noisy_colors_and_rejects_far_ones() {
        let mut cfg = ProduceConfig::default();
        cfg.defaults.erode_border = 0;
        cfg.defaults.tolerance = 30;
        let mask = vec![
            [10, 10, 10],   // near #000000 (dist ~17.3) -> Static
            [5, 160, 250],  // near #00A8FF (dist ~10.7) -> waterfalls (0)
            [200, 50, 200], // far from all configured colors -> Unmapped
        ];
        let snapped = snap_mask(3, 1, &mask, &cfg);
        assert_eq!(
            snapped.labels,
            vec![
                MaskLabel::Static,
                MaskLabel::Effect(0),
                MaskLabel::Unmapped
            ]
        );
        assert_eq!(snapped.unmapped_count, 1);
        assert_eq!(snapped.unmapped_samples, vec![([200, 50, 200], 1)]);
    }

    #[test]
    fn morphological_cleanup_strips_fringe_but_keeps_real_region_and_solid_unmapped() {
        let mut cfg = ProduceConfig::default();
        cfg.defaults.erode_border = 1;
        cfg.defaults.tolerance = 24;

        // 7x7 grid:
        // - 5x5 waterfall block in top-left (0..5, 0..5)
        // - 1-px unmapped fringe column at x=5 next to waterfall
        // - static background elsewhere
        let w = 7u32;
        let h = 7u32;
        let mut mask = vec![MaskColor::BLACK.rgb(); (w * h) as usize];
        for y in 0..5 {
            for x in 0..5 {
                mask[(y * w + x) as usize] = MaskColor::WATERFALLS.rgb();
            }
            mask[(y * w + 5) as usize] = [0, 90, 120]; // anti-aliased fringe
        }
        let snapped = snap_mask(w, h, &mask, &cfg);
        // The 1-px unmapped fringe is absorbed into Static.
        assert_eq!(snapped.unmapped_count, 0);
        // Outer edge at x=4 or y=4 was eroded to Static, interior 4x4 survives.
        assert_eq!(snapped.labels[0], MaskLabel::Effect(0));
        assert_eq!(snapped.labels[4], MaskLabel::Static);
        assert_eq!(snapped.labels[5], MaskLabel::Static);

        // Now place a solid 4x4 unconfigured magenta block — its interior must stay Unmapped!
        let mut solid_unmapped = vec![MaskColor::BLACK.rgb(); (w * h) as usize];
        for y in 1..5 {
            for x in 1..5 {
                solid_unmapped[(y * w + x) as usize] = [255, 0, 255];
            }
        }
        let snapped2 = snap_mask(w, h, &solid_unmapped, &cfg);
        assert_eq!(snapped2.unmapped_count, 4); // 2x2 interior survives border absorption
    }
}
