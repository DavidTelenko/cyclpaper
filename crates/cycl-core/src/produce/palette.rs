//! Deterministic partitioned palette allocation, median-cut quantization, and ramp construction.
//!
//! All data structures use `BTreeMap` / sorted slices with explicit tie-breakers so identical
//! inputs always produce bit-identical palettes and cycle ranges.

use std::collections::BTreeMap;

use crate::image::{MAX_COLORS, Rgba};
use crate::manifest::{Cycle, CycleMode};
use crate::{Error, Result};

use super::{EffectSpec, PalettePolicy, ProduceWarning, RampSort};

/// Fallback static color when an unmasked region is empty yet a placeholder is required.
pub const RGB_STATIC_DEFAULT: [u8; 3] = [0, 0, 0];

/// A single pixel sample inside an animated mask region, used for ramp extraction and sorting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RampSample {
    pub x: u32,
    pub y: u32,
    pub rgb: [u8; 3],
}

/// Allocated contiguous palette range for one active animated effect.
#[derive(Debug, Clone, PartialEq)]
pub struct AllocatedEffect {
    /// Index in `ProduceConfig::effects`.
    pub effect_index: usize,
    pub name: String,
    pub start: u8,
    pub end: u8,
    pub rate_hz: f64,
    pub mode: CycleMode,
    pub ramp_sort: RampSort,
}

impl AllocatedEffect {
    pub fn slots(&self) -> usize {
        usize::from(self.end) - usize::from(self.start) + 1
    }

    pub fn to_cycle(&self) -> Cycle {
        Cycle {
            name: Some(self.name.clone()),
            start: self.start,
            end: self.end,
            rate_hz: self.rate_hz,
            mode: self.mode,
        }
    }
}

/// Partitioned 256-slot CLUT plan: optional transparent index `0`, static slice, and contiguous
/// per-effect animated slices.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteLayout {
    /// Reserved transparent index (`Some(0)` when transparency is active or locked).
    pub transparent_index: Option<u8>,
    /// Inclusive-exclusive static slice `[static_start..static_start + static_budget)`.
    pub static_start: usize,
    pub static_budget: usize,
    /// Allocated animated effects in deterministic config order.
    pub effects: Vec<AllocatedEffect>,
}

impl PaletteLayout {
    /// Total number of palette slots claimed by transparency, static budget, and animated ramps.
    pub fn total_slots(&self) -> usize {
        let trans = usize::from(self.transparent_index.is_some());
        let anim: usize = self.effects.iter().map(AllocatedEffect::slots).sum();
        trans + self.static_budget + anim
    }

    /// Re-packs the layout after static quantization discovers it only needed `used_static` colors
    /// (`<= static_budget`), keeping animated ranges contiguous directly after static.
    pub fn compact_static(&mut self, used_static: usize) {
        let clamped = used_static.min(self.static_budget);
        if clamped == self.static_budget {
            return;
        }
        let delta = self.static_budget - clamped;
        self.static_budget = clamped;
        for eff in &mut self.effects {
            eff.start = (usize::from(eff.start) - delta) as u8;
            eff.end = (usize::from(eff.end) - delta) as u8;
        }
    }
}

/// Computes a non-overlapping, contiguous palette layout.
///
/// `active_effects` lists `(effect_index, spec)` only for effects that actually appear in the
/// mask. Static pixels receive all remaining slots up to 256 after animated ramps are allocated,
/// enforcing `policy.min_static_slots` when `has_static_pixels` is true.
///
/// If requested animated slots exceed the available budget:
/// * `strict == true`: fails with an error.
/// * `strict == false`: emits a [`ProduceWarning`] and proportionally clamps each effect's slot
///   count (preserving at least 2 slots per active effect).
pub fn allocate_layout(
    has_transparent_pixels: bool,
    has_static_pixels: bool,
    policy: PalettePolicy,
    active_effects: &[(usize, &EffectSpec)],
    strict: bool,
) -> Result<(PaletteLayout, Vec<ProduceWarning>)> {
    let mut warnings = Vec::new();
    let transparent_index = (policy.reserve_index_zero || has_transparent_pixels).then_some(0u8);
    let reserved = usize::from(transparent_index.is_some());
    let min_static = if has_static_pixels {
        policy.min_static_slots.max(1)
    } else {
        0
    };

    if reserved + min_static > MAX_COLORS {
        return Err(Error::invalid(
            "palette",
            format!(
                "reserved slots ({reserved}) + min_static_slots ({min_static}) exceeds {MAX_COLORS}"
            ),
        ));
    }

    let anim_budget = MAX_COLORS - reserved - min_static;
    let requested: Vec<usize> = active_effects
        .iter()
        .map(|(_, e)| usize::from(e.slots))
        .collect();
    let total_requested: usize = requested.iter().sum();

    let allocated_slots = if total_requested <= anim_budget {
        requested
    } else {
        let msg = format!(
            "requested {total_requested} animated palette slots across {} active effects, but only {anim_budget} slots remain after reserving {reserved} transparent + {min_static} static slots",
            active_effects.len()
        );
        if strict {
            return Err(Error::invalid("palette", msg));
        }
        let min_required = active_effects.len() * 2;
        if min_required > anim_budget {
            return Err(Error::invalid(
                "palette",
                format!(
                    "{msg}; cannot auto-clamp because {} active effects require at least {min_required} slots",
                    active_effects.len()
                ),
            ));
        }
        let clamped = clamp_slots_proportionally(&requested, anim_budget);
        warnings.push(ProduceWarning::new(
            "slots_clamped",
            format!(
                "{msg}; auto-clamped to {} total animated slots",
                clamped.iter().sum::<usize>()
            ),
        ));
        clamped
    };

    let total_anim: usize = allocated_slots.iter().sum();
    let static_start = reserved;
    let static_budget = if has_static_pixels {
        MAX_COLORS - reserved - total_anim
    } else {
        0
    };

    let mut cursor = static_start + static_budget;
    let mut effects = Vec::with_capacity(active_effects.len());
    for (&(effect_index, spec), slots) in active_effects.iter().zip(allocated_slots) {
        debug_assert!(slots >= 2);
        let start = cursor;
        let end = cursor + slots - 1;
        debug_assert!(end < MAX_COLORS);
        effects.push(AllocatedEffect {
            effect_index,
            name: spec.name.clone(),
            start: start as u8,
            end: end as u8,
            rate_hz: spec.rate_hz,
            mode: spec.mode,
            ramp_sort: spec.ramp_sort,
        });
        cursor = end + 1;
    }

    Ok((
        PaletteLayout {
            transparent_index,
            static_start,
            static_budget,
            effects,
        },
        warnings,
    ))
}

/// Deterministically scales `requested` down so `sum <= budget` while keeping every entry `>= 2`.
fn clamp_slots_proportionally(requested: &[usize], budget: usize) -> Vec<usize> {
    let n = requested.len();
    if n == 0 {
        return Vec::new();
    }
    let extra_budget = budget - n * 2;
    let extra_req: Vec<usize> = requested.iter().map(|&r| r.saturating_sub(2)).collect();
    let total_extra: usize = extra_req.iter().sum();
    if total_extra == 0 {
        return vec![2; n];
    }

    let mut out = vec![2usize; n];
    let mut remainders: Vec<(usize, u128)> = Vec::with_capacity(n);
    let mut assigned = 0usize;
    for (i, &er) in extra_req.iter().enumerate() {
        let num = er as u128 * extra_budget as u128;
        let whole = (num / total_extra as u128) as usize;
        let rem = num % total_extra as u128;
        let take = whole.min(er);
        out[i] += take;
        assigned += take;
        remainders.push((i, rem));
    }

    // Distribute leftover slots by largest remainder (tie-break by lowest index).
    remainders.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut left = extra_budget.saturating_sub(assigned);
    for (i, _) in remainders {
        if left == 0 {
            break;
        }
        if out[i] < requested[i] {
            out[i] += 1;
            left -= 1;
        }
    }
    out
}

/// Rec.709 perceptual luminance in `[0.0, 255.0]`.
#[inline]
pub fn luminance(rgb: [u8; 3]) -> f64 {
    0.2126 * f64::from(rgb[0]) + 0.7152 * f64::from(rgb[1]) + 0.0722 * f64::from(rgb[2])
}

/// Fixed-point perceptual luminance key for deterministic total ordering.
#[inline]
fn luminance_key(rgb: [u8; 3]) -> u32 {
    2126 * u32::from(rgb[0]) + 7152 * u32::from(rgb[1]) + 722 * u32::from(rgb[2])
}

/// HSV hue angle in `[0.0, 360.0)`. Achromatic colors map to `0.0`.
#[inline]
pub fn hue_degrees(rgb: [u8; 3]) -> f64 {
    let r = f64::from(rgb[0]) / 255.0;
    let g = f64::from(rgb[1]) / 255.0;
    let b = f64::from(rgb[2]) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    if delta <= 1e-9 {
        return 0.0;
    }
    let raw = if (max - r).abs() <= 1e-9 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() <= 1e-9 {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    raw.rem_euclid(360.0)
}

/// Perceptually weighted squared RGB distance (fast redmean approximation).
#[inline]
pub fn weighted_rgb_dist_sq(a: [u8; 3], b: [u8; 3]) -> i64 {
    let r_mean = (i64::from(a[0]) + i64::from(b[0])) / 2;
    let dr = i64::from(a[0]) - i64::from(b[0]);
    let dg = i64::from(a[1]) - i64::from(b[1]);
    let db = i64::from(a[2]) - i64::from(b[2]);
    let wr = 512 + r_mean;
    let wg = 1024;
    let wb = 767 - r_mean;
    wr * dr * dr + wg * dg * dg + wb * db * db
}

/// Linearly interpolates two RGB colors by `t` in `[0.0, 1.0]`.
#[inline]
pub fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| -> u8 {
        let v = f64::from(x) + (f64::from(y) - f64::from(x)) * t;
        v.round().clamp(0.0, 255.0) as u8
    };
    [ch(a[0], b[0]), ch(a[1], b[1]), ch(a[2], b[2])]
}

/// Deterministic median-cut + Lloyd k-means quantizer returning at most `max_colors` RGB entries
/// sorted by ascending perceptual luminance.
pub fn quantize_rgb(pixels: &[[u8; 3]], max_colors: usize) -> Vec<[u8; 3]> {
    if max_colors == 0 || pixels.is_empty() {
        return Vec::new();
    }
    let mut hist: BTreeMap<[u8; 3], u64> = BTreeMap::new();
    for &rgb in pixels {
        *hist.entry(rgb).or_insert(0) += 1;
    }

    if hist.len() <= max_colors {
        let mut colors: Vec<[u8; 3]> = hist.into_keys().collect();
        sort_rgb_by_luminance(&mut colors);
        return colors;
    }

    let entries: Vec<([u8; 3], u64)> = hist.into_iter().collect();
    let mut boxes = vec![ColorBox::from_entries(entries)];

    while boxes.len() < max_colors {
        let Some((best_idx, _)) = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.entries.len() > 1 && b.max_weighted_range() > 0)
            .max_by(|(_, a), (_, b)| a.split_key().cmp(&b.split_key()))
        else {
            break;
        };
        let target = boxes.swap_remove(best_idx);
        let (left, right) = target.split();
        boxes.push(left);
        boxes.push(right);
    }

    let mut centroids: Vec<[u8; 3]> = boxes.iter().map(ColorBox::centroid).collect();
    sort_rgb_by_luminance(&mut centroids);

    // Flatten back into deterministic sorted histogram for Lloyd refinement.
    let all_entries: Vec<([u8; 3], u64)> = boxes
        .into_iter()
        .flat_map(|b| b.entries)
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .collect();

    // 3 deterministic Lloyd iterations tighten palette fit on painterly gradients.
    for _ in 0..3 {
        let mut sums = vec![[0u128; 3]; centroids.len()];
        let mut counts = vec![0u128; centroids.len()];
        for &(rgb, count) in &all_entries {
            let best = nearest_rgb_index(&centroids, rgb);
            let w = u128::from(count);
            sums[best][0] += u128::from(rgb[0]) * w;
            sums[best][1] += u128::from(rgb[1]) * w;
            sums[best][2] += u128::from(rgb[2]) * w;
            counts[best] += w;
        }
        let mut changed = false;
        for (i, c) in centroids.iter_mut().enumerate() {
            if let Some(count) = std::num::NonZeroU128::new(counts[i]) {
                let d = count.get();
                let next = [
                    ((sums[i][0] + d / 2) / count) as u8,
                    ((sums[i][1] + d / 2) / count) as u8,
                    ((sums[i][2] + d / 2) / count) as u8,
                ];
                if *c != next {
                    *c = next;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }

    sort_rgb_by_luminance(&mut centroids);
    centroids.dedup();
    centroids
}

/// Returns the index of the perceptually closest color in `palette` (ties broken by lowest index).
#[inline]
pub fn nearest_rgb_index(palette: &[[u8; 3]], rgb: [u8; 3]) -> usize {
    let mut best_idx = 0;
    let mut best_dist = i64::MAX;
    for (i, &cand) in palette.iter().enumerate() {
        let d = weighted_rgb_dist_sq(cand, rgb);
        if d < best_dist {
            best_dist = d;
            best_idx = i;
            if d == 0 {
                break;
            }
        }
    }
    best_idx
}

fn sort_rgb_by_luminance(colors: &mut [[u8; 3]]) {
    colors.sort_by_key(|&c| (luminance_key(c), c[0], c[1], c[2]));
}

struct ColorBox {
    entries: Vec<([u8; 3], u64)>,
    total_count: u64,
    min: [u8; 3],
    max: [u8; 3],
}

impl ColorBox {
    fn from_entries(entries: Vec<([u8; 3], u64)>) -> Self {
        let mut min = [255u8; 3];
        let mut max = [0u8; 3];
        let mut total_count = 0u64;
        for &(rgb, count) in &entries {
            total_count += count;
            for ch in 0..3 {
                min[ch] = min[ch].min(rgb[ch]);
                max[ch] = max[ch].max(rgb[ch]);
            }
        }
        Self {
            entries,
            total_count,
            min,
            max,
        }
    }

    fn channel_weighted_ranges(&self) -> [u64; 3] {
        // Approximate perceptual weights (R: 2, G: 4, B: 1).
        [
            u64::from(self.max[0] - self.min[0]) * 2,
            u64::from(self.max[1] - self.min[1]) * 4,
            u64::from(self.max[2] - self.min[2]),
        ]
    }

    fn max_weighted_range(&self) -> u64 {
        let r = self.channel_weighted_ranges();
        r[0].max(r[1]).max(r[2])
    }

    /// Deterministic priority key: largest perceptual spread weighted by box population,
    /// breaking ties by exact bounds so iteration order never affects splitting.
    fn split_key(&self) -> (u128, u64, [u8; 3], [u8; 3]) {
        let r = self.channel_weighted_ranges();
        let spread = u128::from(r[0] + r[1] + r[2]);
        let score = spread * u128::from(self.total_count);
        (score, self.total_count, self.min, self.max)
    }

    fn split(mut self) -> (Self, Self) {
        let r = self.channel_weighted_ranges();
        let axis = if r[1] >= r[0] && r[1] >= r[2] {
            1
        } else if r[0] >= r[2] {
            0
        } else {
            2
        };
        self.entries
            .sort_by_key(|&(rgb, _)| (rgb[axis], rgb[0], rgb[1], rgb[2]));

        let half = self.total_count / 2;
        let mut acc = 0u64;
        let mut split_at = 1usize;
        for (i, &(_, count)) in self.entries.iter().enumerate() {
            acc += count;
            if acc >= half && i + 1 < self.entries.len() {
                split_at = i + 1;
                break;
            }
        }
        let right = self.entries.split_off(split_at);
        (Self::from_entries(self.entries), Self::from_entries(right))
    }

    fn centroid(&self) -> [u8; 3] {
        if self.total_count == 0 {
            return RGB_STATIC_DEFAULT;
        }
        let mut sums = [0u128; 3];
        let total = u128::from(self.total_count);
        for &(rgb, count) in &self.entries {
            let w = u128::from(count);
            sums[0] += u128::from(rgb[0]) * w;
            sums[1] += u128::from(rgb[1]) * w;
            sums[2] += u128::from(rgb[2]) * w;
        }
        [
            ((sums[0] + total / 2) / total) as u8,
            ((sums[1] + total / 2) / total) as u8,
            ((sums[2] + total / 2) / total) as u8,
        ]
    }
}

/// Builds a smooth, deterministic color ramp of exact length `slots` for an animated region.
///
/// * `Luminance`: strictly monotonic ascending luminance.
/// * `Hue`: monotonically ordered around the hue wheel `[0, 360)`.
/// * `FlowY` / `FlowX`:
///   - For `Forward` / `Reverse`: builds a **closed periodic wave** (`dark -> bright -> dark`)
///     so wrapping from `end` back to `start` is seamless with zero flicker.
///   - For `Pingpong`: builds a smooth monotonic ramp (naturally seamless under bounce).
pub fn build_ramp(
    samples: &[RampSample],
    slots: usize,
    ramp_sort: RampSort,
    mode: CycleMode,
) -> Vec<Rgba> {
    if slots == 0 {
        return Vec::new();
    }
    if samples.is_empty() {
        return vec![[0, 0, 0, 255]; slots];
    }

    let is_periodic_flow = ramp_sort.is_directional() && mode != CycleMode::Pingpong;
    let raw_pixels: Vec<[u8; 3]> = samples.iter().map(|s| s.rgb).collect();

    let extract_k = if is_periodic_flow {
        (slots / 2 + 1).clamp(2, slots)
    } else {
        slots
    };
    let mut stops = quantize_rgb(&raw_pixels, extract_k);
    if stops.is_empty() {
        stops.push(samples[0].rgb);
    }

    match ramp_sort {
        RampSort::Luminance => {
            sort_rgb_by_luminance(&mut stops);
            let resampled = resample_open_ramp(&stops, slots);
            resampled
                .into_iter()
                .map(|[r, g, b]| [r, g, b, 255])
                .collect()
        }
        RampSort::Hue => {
            stops.sort_by(|&a, &b| {
                hue_degrees(a)
                    .total_cmp(&hue_degrees(b))
                    .then_with(|| luminance_key(a).cmp(&luminance_key(b)))
                    .then_with(|| a.cmp(&b))
            });
            let resampled = resample_open_ramp(&stops, slots);
            resampled
                .into_iter()
                .map(|[r, g, b]| [r, g, b, 255])
                .collect()
        }
        RampSort::FlowY | RampSort::FlowX => {
            if is_periodic_flow {
                // Sort representative stops dark -> bright, then build a smooth closed wave
                // so slot `end` wraps naturally back to slot `start`.
                sort_rgb_by_luminance(&mut stops);
                let resampled = resample_periodic_wave(&stops, slots);
                resampled
                    .into_iter()
                    .map(|[r, g, b]| [r, g, b, 255])
                    .collect()
            } else {
                // Pingpong directional ramp: sort stops by average spatial coordinate along axis.
                let centroids = stop_spatial_centroids(samples, &stops, ramp_sort);
                let mut paired: Vec<([u8; 3], f64)> =
                    stops.into_iter().zip(centroids).collect();
                paired.sort_by(|a, b| {
                    a.1.total_cmp(&b.1)
                        .then_with(|| luminance_key(a.0).cmp(&luminance_key(b.0)))
                        .then_with(|| a.0.cmp(&b.0))
                });
                let ordered: Vec<[u8; 3]> = paired.into_iter().map(|(c, _)| c).collect();
                let resampled = resample_open_ramp(&ordered, slots);
                resampled
                    .into_iter()
                    .map(|[r, g, b]| [r, g, b, 255])
                    .collect()
            }
        }
    }
}

/// Computes the mean `y` (for `FlowY`) or `x` (for `FlowX`) coordinate of pixels matching each stop.
fn stop_spatial_centroids(
    samples: &[RampSample],
    stops: &[[u8; 3]],
    ramp_sort: RampSort,
) -> Vec<f64> {
    let mut sum = vec![0u128; stops.len()];
    let mut count = vec![0u128; stops.len()];
    for s in samples {
        let idx = nearest_rgb_index(stops, s.rgb);
        let coord = match ramp_sort {
            RampSort::FlowY => u128::from(s.y),
            RampSort::FlowX => u128::from(s.x),
            _ => 0,
        };
        sum[idx] += coord;
        count[idx] += 1;
    }
    sum.into_iter()
        .zip(count)
        .map(|(s, c)| if c == 0 { 0.0 } else { s as f64 / c as f64 })
        .collect()
}

/// Resamples an ordered list of stops linearly into `slots` colors preserving exact endpoints.
fn resample_open_ramp(stops: &[[u8; 3]], slots: usize) -> Vec<[u8; 3]> {
    debug_assert!(!stops.is_empty());
    if stops.len() == 1 {
        return vec![stops[0]; slots];
    }
    if slots == 1 {
        return vec![stops[0]];
    }
    let last_stop = (stops.len() - 1) as f64;
    let denom = (slots - 1) as f64;
    (0..slots)
        .map(|i| {
            let pos = (i as f64 / denom) * last_stop;
            let lo = (pos.floor() as usize).min(stops.len() - 1);
            let hi = (lo + 1).min(stops.len() - 1);
            lerp_rgb(stops[lo], stops[hi], pos - lo as f64)
        })
        .collect()
}

/// One tonal sub-band inside a multi-band shimmer effect (Mark Ferrari style).
///
/// Keeping each animated cycle confined to a narrow luminance/color neighborhood around
/// `centroid` prevents bright highlights from rotating into dark shadows (and vice versa).
#[derive(Debug, Clone, PartialEq)]
pub struct TonalBand {
    pub centroid: [u8; 3],
    pub lo_luma: f32,
    pub hi_luma: f32,
    pub ramp: Vec<Rgba>,
    pub pixel_count: usize,
}

/// Splits `samples` into up to `requested_bands` deterministic tonal clusters, allocating
/// `total_slots` evenly across non-empty clusters (`>= 2` slots per cluster) and building a
/// smooth, tonally bounded periodic shimmer wave for each band.
pub fn build_tonal_bands(
    samples: &[RampSample],
    total_slots: usize,
    requested_bands: usize,
    mode: CycleMode,
    shimmer: f32,
) -> Vec<TonalBand> {
    if total_slots < 2 || samples.is_empty() {
        return Vec::new();
    }
    let max_bands = if total_slots >= 6 {
        total_slots / 3
    } else {
        total_slots / 2
    };
    let target_bands = requested_bands.clamp(1, max_bands.max(1));
    let raw_pixels: Vec<[u8; 3]> = samples.iter().map(|s| s.rgb).collect();
    let centroids = quantize_rgb(&raw_pixels, target_bands);
    if centroids.is_empty() {
        return Vec::new();
    }

    let mut groups: Vec<Vec<[u8; 3]>> = vec![Vec::new(); centroids.len()];
    for &rgb in &raw_pixels {
        let idx = nearest_rgb_index(&centroids, rgb);
        groups[idx].push(rgb);
    }

    // Keep populated clusters, AND preserve tonally distinct outlier clusters (>= 4 px whose
    // luminance differs by > 35 from every kept centroid) so small dark/bright details inside
    // a mask never get forcibly recolored into the wrong brightness band.
    let min_cluster_pixels = (raw_pixels.len() / (target_bands * 12)).max(4);
    let mut kept_centroids: Vec<[u8; 3]> = centroids
        .iter()
        .zip(&groups)
        .filter(|(_, g)| g.len() >= min_cluster_pixels)
        .map(|(&c, _)| c)
        .collect();
    for (&c, g) in centroids.iter().zip(&groups) {
        if g.len() >= 4 && g.len() < min_cluster_pixels {
            let l_c = luminance(c);
            let far_from_all = kept_centroids
                .iter()
                .all(|&k| (luminance(k) - l_c).abs() > 35.0);
            if far_from_all {
                kept_centroids.push(c);
            }
        }
    }
    sort_rgb_by_luminance(&mut kept_centroids);
    let final_centroids = if kept_centroids.is_empty() {
        centroids
    } else {
        kept_centroids
    };

    let mut active_groups: Vec<Vec<[u8; 3]>> = vec![Vec::new(); final_centroids.len()];
    for &rgb in &raw_pixels {
        let idx = nearest_rgb_index(&final_centroids, rgb);
        active_groups[idx].push(rgb);
    }
    let active_groups: Vec<Vec<[u8; 3]>> = active_groups
        .into_iter()
        .filter(|g| !g.is_empty())
        .collect();
    if active_groups.is_empty() {
        return Vec::new();
    }

    let band_count = active_groups.len();
    let base_slots = total_slots / band_count;
    let extra_slots = total_slots % band_count;

    let max_amp = f64::from(shimmer.clamp(0.02, 1.0)) * 100.0;
    let min_amp = (max_amp * 0.45).clamp(3.0, max_amp);

    let mut bands = Vec::with_capacity(band_count);
    for (i, mut group) in active_groups.into_iter().enumerate() {
        let slots = base_slots + usize::from(i < extra_slots);
        let pixel_count = group.len();
        sort_rgb_by_luminance(&mut group);

        let c_mid = mean_rgb(&group);
        let q_len = (group.len() / 4).max(1);
        let raw_lo = mean_rgb(&group[..q_len]);
        let raw_hi = mean_rgb(&group[group.len() - q_len..]);

        let c_lo = clamp_luma_endpoint(c_mid, raw_lo, false, min_amp, max_amp);
        let c_hi = clamp_luma_endpoint(c_mid, raw_hi, true, min_amp, max_amp);

        let stops = [c_lo, c_mid, c_hi];
        let rgb_ramp = if mode == CycleMode::Pingpong {
            resample_open_ramp(&stops, slots)
        } else {
            resample_periodic_wave(&stops, slots)
        };
        let ramp = rgb_ramp
            .into_iter()
            .map(|[r, g, b]| [r, g, b, 255])
            .collect();

        bands.push(TonalBand {
            centroid: c_mid,
            lo_luma: luminance(c_lo) as f32,
            hi_luma: luminance(c_hi) as f32,
            ramp,
            pixel_count,
        });
    }
    bands
}

fn mean_rgb(colors: &[[u8; 3]]) -> [u8; 3] {
    if colors.is_empty() {
        return RGB_STATIC_DEFAULT;
    }
    let mut sums = [0u128; 3];
    let n = colors.len() as u128;
    for &[r, g, b] in colors {
        sums[0] += u128::from(r);
        sums[1] += u128::from(g);
        sums[2] += u128::from(b);
    }
    [
        ((sums[0] + n / 2) / n) as u8,
        ((sums[1] + n / 2) / n) as u8,
        ((sums[2] + n / 2) / n) as u8,
    ]
}

/// Keeps a band endpoint (`raw`) within `[min_amp, max_amp]` luminance units of `mid` in the
/// requested direction (`brighter == true` for upper crest, `false` for lower trough).
fn clamp_luma_endpoint(
    mid: [u8; 3],
    raw: [u8; 3],
    brighter: bool,
    min_amp: f64,
    max_amp: f64,
) -> [u8; 3] {
    let l_mid = luminance(mid);
    let l_raw = luminance(raw);
    let signed_delta = if brighter {
        l_raw - l_mid
    } else {
        l_mid - l_raw
    };

    if signed_delta > max_amp {
        // Pull extreme outlier back toward mid while preserving its natural hue tint.
        let t = max_amp / signed_delta;
        lerp_rgb(mid, raw, t)
    } else if signed_delta < min_amp {
        // Nudge gently along luminance so even very flat regions visibly shimmer without
        // distorting hue.
        let shift = if brighter { min_amp } else { -min_amp };
        [
            (f64::from(mid[0]) + shift).round().clamp(0.0, 255.0) as u8,
            (f64::from(mid[1]) + shift).round().clamp(0.0, 255.0) as u8,
            (f64::from(mid[2]) + shift).round().clamp(0.0, 255.0) as u8,
        ]
    } else {
        raw
    }
}

/// Resamples `stops` (`0` = darkest, `last` = brightest) into a smooth periodic wave of `slots`
/// entries where `i = 0` is dark, `i = slots / 2` is bright, and `i = slots - 1` returns smoothly
/// toward `i = 0`.
fn resample_periodic_wave(stops: &[[u8; 3]], slots: usize) -> Vec<[u8; 3]> {
    debug_assert!(!stops.is_empty());
    if stops.len() == 1 {
        return vec![stops[0]; slots];
    }
    let last_stop = (stops.len() - 1) as f64;
    (0..slots)
        .map(|i| {
            // Cosine ease produces 0.0 at i=0, 1.0 at i=slots/2, and returns smoothly to 0.0 at i=slots.
            let angle = std::f64::consts::TAU * (i as f64 / slots as f64);
            let wave = 0.5 * (1.0 - angle.cos());
            let pos = wave * last_stop;
            let lo = (pos.floor() as usize).min(stops.len() - 1);
            let hi = (lo + 1).min(stops.len() - 1);
            lerp_rgb(stops[lo], stops[hi], pos - lo as f64)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::produce::{MaskColor, default_effects};

    fn make_spec(name: &str, color: [u8; 3], slots: u16) -> EffectSpec {
        EffectSpec {
            color: MaskColor(color),
            name: name.to_owned(),
            slots,
            rate_hz: 8.0,
            mode: CycleMode::Forward,
            ramp_sort: RampSort::Luminance,
            tolerance: None,
            dither: None,
            wavelength: None,
            bands: None,
            shimmer: None,
            angle_deg: None,
        }
    }

    #[test]
    fn allocate_layout_non_overlapping_and_gives_remainder_to_static() {
        let specs = default_effects();
        let active: Vec<(usize, &EffectSpec)> = specs.iter().enumerate().take(3).collect();
        let policy = PalettePolicy {
            reserve_index_zero: false,
            min_static_slots: 16,
        };
        let (layout, warnings) = allocate_layout(false, true, policy, &active, true).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(layout.transparent_index, None);
        // 16 + 24 + 24 = 64 animated slots -> static gets 256 - 64 = 192 slots (0..192).
        assert_eq!(layout.static_start, 0);
        assert_eq!(layout.static_budget, 192);
        assert_eq!(layout.total_slots(), 256);
        assert_eq!((layout.effects[0].start, layout.effects[0].end), (192, 207));
        assert_eq!((layout.effects[1].start, layout.effects[1].end), (208, 231));
        assert_eq!((layout.effects[2].start, layout.effects[2].end), (232, 255));
    }

    #[test]
    fn allocate_layout_locks_index_zero_when_transparent() {
        let specs = [make_spec("a", [1, 2, 3], 10)];
        let active = [(0, &specs[0])];
        let policy = PalettePolicy {
            reserve_index_zero: false,
            min_static_slots: 16,
        };
        let (layout, _) = allocate_layout(true, true, policy, &active, true).unwrap();
        assert_eq!(layout.transparent_index, Some(0));
        assert_eq!(layout.static_start, 1);
        assert_eq!(layout.static_budget, 245);
        assert_eq!((layout.effects[0].start, layout.effects[0].end), (246, 255));
    }

    #[test]
    fn allocate_layout_overflow_strict_vs_non_strict_clamp() {
        let specs = [
            make_spec("a", [1, 0, 0], 150),
            make_spec("b", [0, 1, 0], 150),
        ];
        let active = [(0, &specs[0]), (1, &specs[1])];
        let policy = PalettePolicy {
            reserve_index_zero: false,
            min_static_slots: 16,
        };
        assert!(allocate_layout(false, true, policy, &active, true).is_err());

        let (layout, warnings) = allocate_layout(false, true, policy, &active, false).unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].code, "slots_clamped");
        assert_eq!(layout.static_budget, 16);
        assert_eq!(layout.effects[0].slots() + layout.effects[1].slots(), 240);
        assert_eq!(layout.effects[0].end + 1, layout.effects[1].start);
        assert_eq!(layout.effects[1].end, 255);
    }

    #[test]
    fn compact_static_keeps_ranges_contiguous() {
        let specs = [make_spec("a", [1, 0, 0], 8), make_spec("b", [0, 1, 0], 4)];
        let active = [(0, &specs[0]), (1, &specs[1])];
        let policy = PalettePolicy {
            reserve_index_zero: true,
            min_static_slots: 16,
        };
        let (mut layout, _) = allocate_layout(false, true, policy, &active, true).unwrap();
        layout.compact_static(5);
        assert_eq!(layout.static_start, 1);
        assert_eq!(layout.static_budget, 5);
        assert_eq!((layout.effects[0].start, layout.effects[0].end), (6, 13));
        assert_eq!((layout.effects[1].start, layout.effects[1].end), (14, 17));
        assert_eq!(layout.total_slots(), 18);
    }

    #[test]
    fn luminance_ramp_is_monotonic_and_deterministic() {
        let mut samples = Vec::new();
        for i in 0..64u8 {
            samples.push(RampSample {
                x: u32::from(i),
                y: 0,
                rgb: [i.wrapping_mul(3), i.wrapping_mul(4), 255 - i],
            });
        }
        let ramp_a = build_ramp(&samples, 16, RampSort::Luminance, CycleMode::Forward);
        let ramp_b = build_ramp(&samples, 16, RampSort::Luminance, CycleMode::Forward);
        assert_eq!(ramp_a, ramp_b);
        assert_eq!(ramp_a.len(), 16);
        for w in ramp_a.windows(2) {
            let l0 = luminance([w[0][0], w[0][1], w[0][2]]);
            let l1 = luminance([w[1][0], w[1][1], w[1][2]]);
            assert!(l0 <= l1 + 1e-6, "non-monotonic luminance: {l0} > {l1}");
        }
    }

    #[test]
    fn flow_forward_builds_smooth_periodic_wave() {
        let samples: Vec<RampSample> = (0..32u8)
            .map(|i| RampSample {
                x: 0,
                y: u32::from(i),
                rgb: [i * 4, i * 6, 100 + i * 4],
            })
            .collect();
        let ramp = build_ramp(&samples, 16, RampSort::FlowY, CycleMode::Forward);
        assert_eq!(ramp.len(), 16);
        // Darkest near slot 0, brightest near slot 8, and slot 15 smoothly approaches slot 0.
        let l0 = luminance([ramp[0][0], ramp[0][1], ramp[0][2]]);
        let l_mid = luminance([ramp[8][0], ramp[8][1], ramp[8][2]]);
        let l_last = luminance([ramp[15][0], ramp[15][1], ramp[15][2]]);
        assert!(l_mid > l0 + 20.0, "expected crest at mid ramp: {l0} vs {l_mid}");
        assert!(
            (l_last - l0).abs() < (l_mid - l0) * 0.25,
            "wrap boundary not smooth: l0={l0}, l_last={l_last}, l_mid={l_mid}"
        );
    }

    #[test]
    fn quantizer_is_deterministic_regardless_of_input_order() {
        let mut pixels = Vec::new();
        for r in (0..=240).step_by(20) {
            for g in (0..=240).step_by(30) {
                pixels.push([r as u8, g as u8, ((r + g) % 256) as u8]);
            }
        }
        let mut reversed = pixels.clone();
        reversed.reverse();
        assert_eq!(quantize_rgb(&pixels, 16), quantize_rgb(&reversed, 16));
    }
}
