//! Region-isolated index mapping and dithering (`none`, `bayer4`, `bayer8`, `atkinson`,
//! `floyd_steinberg`).
//!
//! Every pixel is mapped strictly into its own partition (`transparent`, `static`, or its exact
//! animated effect's `[start..=end]` ramp). Error diffusion never propagates across region
//! boundaries, preventing mask bleeding.

use crate::image::Rgba;
use crate::manifest::CycleMode;

use super::mask::MaskLabel;
use super::palette::{AllocatedEffect, PaletteLayout, luminance, nearest_rgb_index};
use super::{DitherMode, ProduceConfig};

/// One sub-band target inside a multi-band shimmer effect.
#[derive(Debug, Clone)]
pub struct BandTarget {
    pub alloc: AllocatedEffect,
    pub centroid: [u8; 3],
    pub lo_luma: f32,
    pub hi_luma: f32,
}

/// Mapping strategy for one active semantic mask effect.
#[derive(Debug, Clone)]
pub enum EffectMappingPlan {
    /// Single contiguous ramp for the entire mask effect.
    Single(AllocatedEffect),
    /// Multiple tonally-bounded shimmer bands inside the mask effect's palette slice.
    MultiBand {
        effect_index: usize,
        bands: Vec<BandTarget>,
    },
}

impl EffectMappingPlan {
    fn effect_index(&self) -> usize {
        match self {
            Self::Single(a) => a.effect_index,
            Self::MultiBand { effect_index, .. } => *effect_index,
        }
    }
}

/// Normalized 4×4 Bayer threshold matrix (`0..16`).
const BAYER4: [[u8; 4]; 4] = [
    [0, 8, 2, 10],
    [12, 4, 14, 6],
    [3, 11, 1, 9],
    [15, 7, 13, 5],
];

/// Normalized 8×8 Bayer threshold matrix (`0..64`).
const BAYER8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

/// Centered Bayer threshold in `[-0.5, +0.5)`.
#[inline]
fn bayer_centered(x: usize, y: usize, mode: DitherMode) -> f32 {
    match mode {
        DitherMode::Bayer4 => (f32::from(BAYER4[y & 3][x & 3]) + 0.5) / 16.0 - 0.5,
        DitherMode::Bayer8 => (f32::from(BAYER8[y & 7][x & 7]) + 0.5) / 64.0 - 0.5,
        _ => 0.0,
    }
}

/// Converts a wave travel angle in degrees (`0°` = `+x`, `90°` = `+y`) into a unit direction
/// vector `(dx, dy)`, snapping near-cardinal trig epsilon cleanly to `0.0`.
#[inline]
fn angle_unit_vec(angle_deg: f32) -> (f32, f32) {
    let rad = angle_deg.to_radians();
    let mut dx = rad.cos();
    let mut dy = rad.sin();
    if dx.abs() < 1e-6 {
        dx = 0.0;
    }
    if dy.abs() < 1e-6 {
        dy = 0.0;
    }
    (dx, dy)
}

/// Deterministic integer-lattice hash in `[-1.0, 1.0]` for smooth 2D organic wave warping.
#[inline]
fn lattice_hash(ix: i32, iy: i32) -> f32 {
    let mut h = (ix as u32)
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add((iy as u32).wrapping_mul(0x85EB_CA77));
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h as f32 / u32::MAX as f32) * 2.0 - 1.0
}

/// Smooth 2D value noise in `[-1.0, 1.0]` with C1 smoothstep interpolation.
fn value_noise_2d(x: f32, y: f32) -> f32 {
    let fx = x.floor();
    let fy = y.floor();
    let ix = fx as i32;
    let iy = fy as i32;
    let tx = x - fx;
    let ty = y - fy;
    let u = tx * tx * (3.0 - 2.0 * tx);
    let v = ty * ty * (3.0 - 2.0 * ty);

    let a = lattice_hash(ix, iy);
    let b = lattice_hash(ix + 1, iy);
    let c = lattice_hash(ix, iy + 1);
    let d = lattice_hash(ix + 1, iy + 1);

    let top = a + (b - a) * u;
    let bot = c + (d - c) * u;
    top + (bot - top) * v
}

/// Two-octave anisotropic organic phase warp in `[-1.0, 1.0]`, elongated along the wave front
/// (`across`) so shimmer reads as natural water ripples or drifting clouds instead of rigid bars.
fn organic_wave_warp(along: f32, across: f32, wavelength: f32) -> f32 {
    let u = across / (wavelength * 2.4).max(4.0);
    let v = along / (wavelength * 1.4).max(4.0);
    let n1 = value_noise_2d(u, v);
    let n2 = value_noise_2d(u * 2.03 + 17.3, v * 2.03 + 31.7);
    (0.72 * n1 + 0.28 * n2).clamp(-1.0, 1.0)
}

/// Maps all pixels of `image` into palette indices strictly respecting `layout`, `plans`, and
/// `labels`.
#[allow(clippy::too_many_arguments)]
pub fn map_indices(
    width: u32,
    height: u32,
    image: &[Rgba],
    labels: &[MaskLabel],
    palette: &[Rgba],
    layout: &PaletteLayout,
    plans: &[EffectMappingPlan],
    config: &ProduceConfig,
) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let total = w * h;
    let mut out = vec![0u8; total];

    let palette_rgb: Vec<[u8; 3]> = palette.iter().map(|c| [c[0], c[1], c[2]]).collect();

    // Precompute ownership tag per pixel:
    // -1 = transparent, 0 = static, (1 + plan_pos) = animated plan `plan_pos`.
    let mut plan_lookup = vec![None; config.effects.len()];
    for (pos, plan) in plans.iter().enumerate() {
        plan_lookup[plan.effect_index()] = Some(pos);
    }

    let mut owner = vec![0i16; total];
    for i in 0..total {
        if layout.transparent_index.is_some() && image[i][3] < 255 {
            owner[i] = -1;
            out[i] = 0;
        } else {
            owner[i] = match labels[i] {
                MaskLabel::Effect(e) => plan_lookup[e].map_or(0, |pos| (pos + 1) as i16),
                MaskLabel::Static | MaskLabel::Unmapped => 0,
            };
        }
    }

    // 1. Map static region strictly into `palette[static_start..static_start + static_budget]`.
    if layout.static_budget > 0 {
        let slice = &palette_rgb[layout.static_start..layout.static_start + layout.static_budget];
        let spread = (165.0 / (slice.len() as f32).cbrt()).clamp(10.0, 36.0);
        map_color_region(
            w,
            h,
            image,
            &owner,
            0,
            slice,
            layout.static_start as u8,
            config.defaults.dither,
            spread,
            &mut out,
        );
    }

    // 2. Map each active animated effect strictly into its assigned `[start..=end]` slice(s).
    for (pos, plan) in plans.iter().enumerate() {
        let tag = (pos + 1) as i16;
        match plan {
            EffectMappingPlan::Single(eff) => {
                let dither = config.effect_dither(eff.effect_index);
                if eff.ramp_sort.is_directional() {
                    let wavelength = config.effect_wavelength(eff.effect_index);
                    let angle_deg = config.effect_angle_deg(eff.effect_index);
                    map_directional_flow_region(
                        w,
                        h,
                        image,
                        &owner,
                        tag,
                        eff,
                        wavelength,
                        angle_deg,
                        dither,
                        &mut out,
                    );
                } else {
                    let start = usize::from(eff.start);
                    let end = usize::from(eff.end);
                    let slice = &palette_rgb[start..=end];
                    let spread = (220.0 / slice.len() as f32).clamp(8.0, 32.0);
                    map_color_region(
                        w,
                        h,
                        image,
                        &owner,
                        tag,
                        slice,
                        eff.start,
                        dither,
                        spread,
                        &mut out,
                    );
                }
            }
            EffectMappingPlan::MultiBand {
                effect_index,
                bands,
            } => {
                let dither = config.effect_dither(*effect_index);
                let wavelength = config.effect_wavelength(*effect_index);
                let angle_deg = config.effect_angle_deg(*effect_index);
                map_multiband_shimmer_region(
                    w,
                    h,
                    image,
                    &owner,
                    tag,
                    bands,
                    wavelength,
                    angle_deg,
                    dither,
                    &mut out,
                );
            }
        }
    }

    out
}

/// Maps pixels in a multi-band tonal shimmer region:
/// 1. Assigns each pixel to its perceptually closest tonal band (with gentle ordered Bayer
///    dithering on band transitions so gradients stay seamless).
/// 2. Assigns the pixel's slot inside that band's closed periodic shimmer wave using an
///    organically warped wave traveling along `angle_deg` coupled with source artwork luminance,
///    preventing rigid straight-line striping while preserving natural tonal structure.
#[allow(clippy::too_many_arguments)]
fn map_multiband_shimmer_region(
    w: usize,
    h: usize,
    image: &[Rgba],
    owner: &[i16],
    tag: i16,
    bands: &[BandTarget],
    wavelength: f32,
    angle_deg: f32,
    dither: DitherMode,
    out: &mut [u8],
) {
    if bands.is_empty() {
        return;
    }
    let centroids: Vec<[u8; 3]> = bands.iter().map(|b| b.centroid).collect();
    let wavelength = wavelength.max(2.0);
    let (dx, dy) = angle_unit_vec(angle_deg);
    let bayer_for_boundary = match dither {
        DitherMode::None => DitherMode::None,
        DitherMode::Bayer8 => DitherMode::Bayer8,
        _ => DitherMode::Bayer4,
    };

    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if owner[i] != tag {
                continue;
            }
            let c = image[i];
            let jittered = if bayer_for_boundary == DitherMode::None {
                [c[0], c[1], c[2]]
            } else {
                let d = bayer_centered(x, y, bayer_for_boundary) * 16.0;
                [
                    (f32::from(c[0]) + d).round().clamp(0.0, 255.0) as u8,
                    (f32::from(c[1]) + d).round().clamp(0.0, 255.0) as u8,
                    (f32::from(c[2]) + d).round().clamp(0.0, 255.0) as u8,
                ]
            };
            let b_idx = nearest_rgb_index(&centroids, jittered);
            let band = &bands[b_idx];
            let slots = band.alloc.slots();
            let slots_f = slots as f32;

            let luma = luminance([c[0], c[1], c[2]]) as f32;
            let luma_span = (band.hi_luma - band.lo_luma).max(1.0);
            let local_luma_norm = ((luma - band.lo_luma) / luma_span).clamp(0.0, 1.0);

            let xf = x as f32;
            let yf = y as f32;
            let along = xf * dx + yf * dy;
            let across = -xf * dy + yf * dx;
            let warp = organic_wave_warp(along, across, wavelength);

            let dither_offset = match dither {
                DitherMode::Bayer4 | DitherMode::Bayer8 => bayer_centered(x, y, dither),
                _ => 0.0,
            };

            if band.alloc.mode != CycleMode::Pingpong {
                let base_phase =
                    along / wavelength + warp * 0.75 + (local_luma_norm - 0.5) * 0.65;
                let slot_pos = (base_phase * slots_f + dither_offset).rem_euclid(slots_f);
                let chosen = (slot_pos.round() as usize) % slots;
                out[i] = band.alloc.start + chosen as u8;
            } else {
                let u = (along / wavelength + warp * 0.5).rem_euclid(2.0);
                let tri = if u <= 1.0 { u } else { 2.0 - u };
                let blended = (tri * 0.45 + local_luma_norm * 0.55).clamp(0.0, 1.0);
                let max_slot = (slots - 1) as f32;
                let slot_pos = (blended * max_slot + dither_offset).clamp(0.0, max_slot);
                out[i] = band.alloc.start + slot_pos.round() as u8;
            }
        }
    }
}

/// Maps pixels with `owner[i] == tag` to nearest colors in `slice` with offset `base_index`.
#[allow(clippy::too_many_arguments)]
fn map_color_region(
    w: usize,
    h: usize,
    image: &[Rgba],
    owner: &[i16],
    tag: i16,
    slice: &[[u8; 3]],
    base_index: u8,
    dither: DitherMode,
    bayer_spread: f32,
    out: &mut [u8],
) {
    debug_assert!(!slice.is_empty());
    match dither {
        DitherMode::None | DitherMode::Bayer4 | DitherMode::Bayer8 => {
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    if owner[i] != tag {
                        continue;
                    }
                    let px = image[i];
                    let target = if dither == DitherMode::None {
                        [px[0], px[1], px[2]]
                    } else {
                        let delta = bayer_centered(x, y, dither) * bayer_spread;
                        [
                            (f32::from(px[0]) + delta).round().clamp(0.0, 255.0) as u8,
                            (f32::from(px[1]) + delta).round().clamp(0.0, 255.0) as u8,
                            (f32::from(px[2]) + delta).round().clamp(0.0, 255.0) as u8,
                        ]
                    };
                    let local = nearest_rgb_index(slice, target);
                    out[i] = base_index + local as u8;
                }
            }
        }
        DitherMode::FloydSteinberg | DitherMode::Atkinson => {
            // Isolated per-region RGB error buffer; errors never diffuse across `owner[n] != tag`.
            let mut err = vec![[0.0f32; 3]; w * h];
            let kernel: &[(isize, isize, f32)] = match dither {
                DitherMode::FloydSteinberg => &[
                    (1, 0, 7.0 / 16.0),
                    (-1, 1, 3.0 / 16.0),
                    (0, 1, 5.0 / 16.0),
                    (1, 1, 1.0 / 16.0),
                ],
                DitherMode::Atkinson => &[
                    (1, 0, 1.0 / 8.0),
                    (2, 0, 1.0 / 8.0),
                    (-1, 1, 1.0 / 8.0),
                    (0, 1, 1.0 / 8.0),
                    (1, 1, 1.0 / 8.0),
                    (0, 2, 1.0 / 8.0),
                ],
                _ => &[],
            };

            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    if owner[i] != tag {
                        continue;
                    }
                    let px = image[i];
                    // Clamp diffused error gently so extreme fringes never ring.
                    let tr = (f32::from(px[0]) + err[i][0].clamp(-48.0, 48.0))
                        .round()
                        .clamp(0.0, 255.0);
                    let tg = (f32::from(px[1]) + err[i][1].clamp(-48.0, 48.0))
                        .round()
                        .clamp(0.0, 255.0);
                    let tb = (f32::from(px[2]) + err[i][2].clamp(-48.0, 48.0))
                        .round()
                        .clamp(0.0, 255.0);

                    let local = nearest_rgb_index(slice, [tr as u8, tg as u8, tb as u8]);
                    out[i] = base_index + local as u8;
                    let chosen = slice[local];

                    let er = tr - f32::from(chosen[0]);
                    let eg = tg - f32::from(chosen[1]);
                    let eb = tb - f32::from(chosen[2]);

                    for &(dx, dy, weight) in kernel {
                        let nx = x as isize + dx;
                        let ny = y as isize + dy;
                        if nx >= 0 && nx < w as isize && ny >= 0 && ny < h as isize {
                            let ni = ny as usize * w + nx as usize;
                            if owner[ni] == tag {
                                err[ni][0] += er * weight;
                                err[ni][1] += eg * weight;
                                err[ni][2] += eb * weight;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Maps pixels in a directional (`FlowY` / `FlowX`) mask using hybrid spatial-phase + local
/// luminance modulation so painted waterfalls, fire, and streams exhibit continuous directional
/// motion while preserving source highlights and shading texture.
#[allow(clippy::too_many_arguments)]
fn map_directional_flow_region(
    w: usize,
    h: usize,
    image: &[Rgba],
    owner: &[i16],
    tag: i16,
    eff: &AllocatedEffect,
    wavelength: f32,
    angle_deg: f32,
    dither: DitherMode,
    out: &mut [u8],
) {
    let slots = eff.slots();
    debug_assert!(slots >= 2);

    // Compute robust 5th–95th percentile luminance across this mask region.
    let mut lumas: Vec<f32> = Vec::new();
    for (i, &own) in owner.iter().enumerate() {
        if own == tag {
            let c = image[i];
            lumas.push(luminance([c[0], c[1], c[2]]) as f32);
        }
    }
    if lumas.is_empty() {
        return;
    }
    lumas.sort_by(f32::total_cmp);
    let p_lo = lumas[(lumas.len() - 1) * 5 / 100];
    let p_hi = lumas[(lumas.len() - 1) * 95 / 100];
    let luma_span = (p_hi - p_lo).max(1.0);

    let periodic = eff.mode != CycleMode::Pingpong;
    let wavelength = wavelength.max(2.0);
    let slots_f = slots as f32;
    let (dx, dy) = angle_unit_vec(angle_deg);

    let mut phase_err = if matches!(dither, DitherMode::FloydSteinberg | DitherMode::Atkinson) {
        vec![0.0f32; w * h]
    } else {
        Vec::new()
    };

    let kernel: &[(isize, isize, f32)] = match dither {
        DitherMode::FloydSteinberg => &[
            (1, 0, 7.0 / 16.0),
            (-1, 1, 3.0 / 16.0),
            (0, 1, 5.0 / 16.0),
            (1, 1, 1.0 / 16.0),
        ],
        DitherMode::Atkinson => &[
            (1, 0, 1.0 / 8.0),
            (2, 0, 1.0 / 8.0),
            (-1, 1, 1.0 / 8.0),
            (0, 1, 1.0 / 8.0),
            (1, 1, 1.0 / 8.0),
            (0, 2, 1.0 / 8.0),
        ],
        _ => &[],
    };

    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if owner[i] != tag {
                continue;
            }
            let c = image[i];
            let luma_norm = ((luminance([c[0], c[1], c[2]]) as f32 - p_lo) / luma_span)
                .clamp(0.0, 1.0);
            let coord = x as f32 * dx + y as f32 * dy;

            if periodic {
                // Spatial wave advances along +coord (`Forward` rotates right -> motion along +coord,
                // `Reverse` rotates left -> motion along -coord) warped organically by painted luminance.
                let base_phase = coord / wavelength + (luma_norm - 0.5) * 0.65;
                let slot_pos = match dither {
                    DitherMode::None => base_phase * slots_f,
                    DitherMode::Bayer4 | DitherMode::Bayer8 => {
                        base_phase * slots_f + bayer_centered(x, y, dither)
                    }
                    DitherMode::FloydSteinberg | DitherMode::Atkinson => {
                        base_phase * slots_f + phase_err[i].clamp(-0.75, 0.75)
                    }
                };
                let wrapped = slot_pos.rem_euclid(slots_f);
                let chosen = (wrapped.round() as usize) % slots;
                out[i] = eff.start + chosen as u8;

                if !kernel.is_empty() {
                    // Shortest signed circular residual on `[0, slots)`.
                    let mut resid = wrapped - chosen as f32;
                    if resid > slots_f * 0.5 {
                        resid -= slots_f;
                    } else if resid < -slots_f * 0.5 {
                        resid += slots_f;
                    }
                    for &(dx, dy, weight) in kernel {
                        let nx = x as isize + dx;
                        let ny = y as isize + dy;
                        if nx >= 0 && nx < w as isize && ny >= 0 && ny < h as isize {
                            let ni = ny as usize * w + nx as usize;
                            if owner[ni] == tag {
                                phase_err[ni] += resid * weight;
                            }
                        }
                    }
                }
            } else {
                // Pingpong directional flow: triangle wave along coord blended with local luminance.
                let u = (coord / wavelength).rem_euclid(2.0);
                let tri = if u <= 1.0 { u } else { 2.0 - u };
                let blended = (tri * 0.55 + luma_norm * 0.45).clamp(0.0, 1.0);
                let max_slot = (slots - 1) as f32;
                let slot_pos = match dither {
                    DitherMode::None => blended * max_slot,
                    DitherMode::Bayer4 | DitherMode::Bayer8 => {
                        blended * max_slot + bayer_centered(x, y, dither)
                    }
                    DitherMode::FloydSteinberg | DitherMode::Atkinson => {
                        blended * max_slot + phase_err[i].clamp(-0.75, 0.75)
                    }
                };
                let clamped = slot_pos.clamp(0.0, max_slot);
                let chosen = clamped.round() as usize;
                out[i] = eff.start + chosen as u8;

                if !kernel.is_empty() {
                    let resid = clamped - chosen as f32;
                    for &(dx, dy, weight) in kernel {
                        let nx = x as isize + dx;
                        let ny = y as isize + dy;
                        if nx >= 0 && nx < w as isize && ny >= 0 && ny < h as isize {
                            let ni = ny as usize * w + nx as usize;
                            if owner[ni] == tag {
                                phase_err[ni] += resid * weight;
                            }
                        }
                    }
                }
            }
        }
    }
}
