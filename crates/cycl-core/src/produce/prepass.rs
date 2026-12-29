//! Optional deterministic pre-quantization image polish (denoise, cell flattening, saturation).
//!
//! All filters are disabled by default ([`PrepassConfig::default`]) and preserve alpha intact.

use crate::image::Rgba;

use super::PrepassConfig;

/// Applies optional pre-quantization polish in-place:
/// 1. Edge-preserving light denoise (`denoise > 0`)
/// 2. Edge-guided cell flattening (`flatten > 0`)
/// 3. Luminance-preserving saturation boost (`saturation != 1.0`)
pub fn apply_prepass(width: u32, height: u32, pixels: &mut [Rgba], cfg: PrepassConfig) {
    if cfg.is_identity() || width == 0 || height == 0 || pixels.is_empty() {
        return;
    }
    let w = width as usize;
    let h = height as usize;

    if cfg.denoise > 0.0 {
        bilateral_pass(w, h, pixels, 1, 14.0 + cfg.denoise * 28.0, cfg.denoise);
    }

    if cfg.flatten > 0.0 {
        let range_sigma = 18.0 + cfg.flatten * 42.0;
        let strength = (0.35 + 0.65 * cfg.flatten).min(1.0);
        bilateral_pass(w, h, pixels, 2, range_sigma, strength);
        bilateral_pass(w, h, pixels, 2, range_sigma * 0.85, strength);
    }

    if (cfg.saturation - 1.0).abs() >= 1e-6 {
        let sat = cfg.saturation;
        for px in pixels.iter_mut() {
            let r = f32::from(px[0]);
            let g = f32::from(px[1]);
            let b = f32::from(px[2]);
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            px[0] = (luma + (r - luma) * sat).round().clamp(0.0, 255.0) as u8;
            px[1] = (luma + (g - luma) * sat).round().clamp(0.0, 255.0) as u8;
            px[2] = (luma + (b - luma) * sat).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Deterministic edge-preserving bilateral filter blended with the source by `mix` in `[0, 1]`.
fn bilateral_pass(
    w: usize,
    h: usize,
    pixels: &mut [Rgba],
    radius: isize,
    range_sigma: f32,
    mix: f32,
) {
    let src = pixels.to_vec();
    let inv_two_range_sq = 1.0 / (2.0 * range_sigma * range_sigma).max(1e-6);
    let spatial_sigma = (radius as f32).max(1.0);
    let inv_two_spatial_sq = 1.0 / (2.0 * spatial_sigma * spatial_sigma);
    let mix = mix.clamp(0.0, 1.0);

    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            let center = src[idx];
            if center[3] == 0 {
                continue;
            }
            let cr = f32::from(center[0]);
            let cg = f32::from(center[1]);
            let cb = f32::from(center[2]);

            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_w = 0.0f32;

            for dy in -radius..=radius {
                let ny = y as isize + dy;
                if ny < 0 || ny >= h as isize {
                    continue;
                }
                for dx in -radius..=radius {
                    let nx = x as isize + dx;
                    if nx < 0 || nx >= w as isize {
                        continue;
                    }
                    let nb = src[ny as usize * w + nx as usize];
                    if nb[3] == 0 {
                        continue;
                    }
                    let dr = f32::from(nb[0]) - cr;
                    let dg = f32::from(nb[1]) - cg;
                    let db = f32::from(nb[2]) - cb;
                    let color_dist_sq = dr * dr + dg * dg + db * db;
                    let spatial_dist_sq = (dx * dx + dy * dy) as f32;
                    let weight = (-spatial_dist_sq * inv_two_spatial_sq
                        - color_dist_sq * inv_two_range_sq)
                        .exp();
                    acc_r += f32::from(nb[0]) * weight;
                    acc_g += f32::from(nb[1]) * weight;
                    acc_b += f32::from(nb[2]) * weight;
                    acc_w += weight;
                }
            }

            if acc_w > 0.0 {
                let fr = acc_r / acc_w;
                let fg = acc_g / acc_w;
                let fb = acc_b / acc_w;
                pixels[idx][0] = (cr + (fr - cr) * mix).round().clamp(0.0, 255.0) as u8;
                pixels[idx][1] = (cg + (fg - cg) * mix).round().clamp(0.0, 255.0) as u8;
                pixels[idx][2] = (cb + (fb - cb) * mix).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_prepass_is_identity() {
        let orig = vec![[10, 40, 200, 255], [200, 120, 50, 128]];
        let mut copy = orig.clone();
        apply_prepass(2, 1, &mut copy, PrepassConfig::default());
        assert_eq!(copy, orig);
    }

    #[test]
    fn saturation_boost_increases_chroma_and_preserves_alpha() {
        let mut pixels = vec![[180, 100, 100, 123]];
        apply_prepass(
            1,
            1,
            &mut pixels,
            PrepassConfig {
                denoise: 0.0,
                saturation: 1.5,
                flatten: 0.0,
            },
        );
        assert!(pixels[0][0] > 180);
        assert!(pixels[0][1] < 100);
        assert_eq!(pixels[0][3], 123);
    }

    #[test]
    fn denoise_and_flatten_preserve_hard_edges() {
        let mut pixels = vec![[20, 20, 20, 255]; 16];
        for y in 0..4 {
            for x in 2..4 {
                pixels[y * 4 + x] = [240, 240, 240, 255];
            }
        }
        apply_prepass(
            4,
            4,
            &mut pixels,
            PrepassConfig {
                denoise: 0.5,
                saturation: 1.0,
                flatten: 0.5,
            },
        );
        assert!(pixels[0][0] < 35, "dark side bled too much: {:?}", pixels[0]);
        assert!(
            pixels[3][0] > 225,
            "bright side bled too much: {:?}",
            pixels[3]
        );
    }
}
