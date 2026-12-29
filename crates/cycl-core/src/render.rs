//! Palette LUT expansion of indexed pixels into packed 32-bit pixels.
//!
//! The first frame expands every pixel; later frames only rewrite runs of pixels whose index
//! belongs to an animated range (canvascycle `optimize`), which keeps 1080p well above 1000 fps.

use crate::animator::Animator;
use crate::image::{IndexedImage, MAX_COLORS, Rgba};

/// Packed pixel layout of the output buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Bytes in memory are `r, g, b, a` (PNG/APNG, GPU `Rgba8Unorm`).
    Rgba8,
    /// `u32` value `0xAARRGGBB` (softbuffer, `wl_shm` ARGB8888/XRGB8888).
    Argb32,
}

impl PixelFormat {
    #[inline]
    pub fn pack(self, [r, g, b, a]: Rgba) -> u32 {
        match self {
            Self::Rgba8 => u32::from_ne_bytes([r, g, b, a]),
            Self::Argb32 => u32::from_be_bytes([a, r, g, b]),
        }
    }
}

/// Builds a 256-entry lookup table of packed colors.
pub fn build_lut(palette: &[Rgba; MAX_COLORS], format: PixelFormat) -> [u32; MAX_COLORS] {
    palette.map(|c| format.pack(c))
}

/// Expands every pixel through `lut`.
#[inline]
pub fn expand(pixels: &[u8], lut: &[u32; MAX_COLORS], out: &mut [u32]) {
    for (o, &p) in out.iter_mut().zip(pixels) {
        *o = lut[usize::from(p)];
    }
}

/// Contiguous runs of pixels referencing animated palette indices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnimatedRuns {
    runs: Vec<(usize, usize)>,
    covered: usize,
}

impl AnimatedRuns {
    pub fn new(pixels: &[u8], animated: &[bool; MAX_COLORS]) -> Self {
        let mut runs = Vec::new();
        let mut covered = 0;
        let mut start = None;
        for (i, &p) in pixels.iter().enumerate() {
            match (animated[usize::from(p)], start) {
                (true, None) => start = Some(i),
                (false, Some(s)) => {
                    runs.push((s, i));
                    covered += i - s;
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(s) = start {
            runs.push((s, pixels.len()));
            covered += pixels.len() - s;
        }
        Self { runs, covered }
    }

    /// Number of animated pixels.
    pub fn covered(&self) -> usize {
        self.covered
    }

    pub fn run_count(&self) -> usize {
        self.runs.len()
    }

    /// Re-expands only animated pixels.
    #[inline]
    pub fn expand(&self, pixels: &[u8], lut: &[u32; MAX_COLORS], out: &mut [u32]) {
        for &(s, e) in &self.runs {
            expand(&pixels[s..e], lut, &mut out[s..e]);
        }
    }
}

/// Incremental CPU renderer for one image.
#[derive(Debug, Clone)]
pub struct Renderer {
    width: u32,
    height: u32,
    format: PixelFormat,
    pixels: Vec<u8>,
    runs: AnimatedRuns,
    palette: [Rgba; MAX_COLORS],
    buf: Vec<u32>,
    primed: bool,
}

impl Renderer {
    pub fn new(image: &IndexedImage, animator: &Animator, format: PixelFormat) -> Self {
        Self {
            width: image.width,
            height: image.height,
            format,
            runs: AnimatedRuns::new(&image.pixels, &animator.animated_indices()),
            pixels: image.pixels.clone(),
            palette: [[0; 4]; MAX_COLORS],
            buf: vec![0; image.pixels.len()],
            primed: false,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn runs(&self) -> &AnimatedRuns {
        &self.runs
    }

    /// Forces the next frame to expand every pixel (e.g. after the target buffer was lost).
    pub fn invalidate(&mut self) {
        self.primed = false;
    }

    /// Renders the animator's current palette and returns the packed frame.
    pub fn render(&mut self, animator: &Animator) -> &[u32] {
        animator.palette_into(&mut self.palette);
        let lut = build_lut(&self.palette, self.format);
        if self.primed {
            self.runs.expand(&self.pixels, &lut, &mut self.buf);
        } else {
            expand(&self.pixels, &lut, &mut self.buf);
            self.primed = true;
        }
        &self.buf
    }

    /// Last rendered frame.
    pub fn frame(&self) -> &[u32] {
        &self.buf
    }

    /// Last rendered frame as bytes (layout according to [`PixelFormat`]).
    pub fn frame_bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.buf)
    }
}

/// Copies `src` (`src_w × src_h`, `0xAARRGGBB` `u32` pixels from [`PixelFormat::Argb32`]) into
/// `dst` (`dst_w × dst_h × 4` bytes in little-endian `[B, G, R, A]` layout — matching `wl_shm`
/// `Xrgb8888`/`Argb8888` and Windows top-down 32bpp `BI_RGB` DIBs), scaling to cover the
/// destination while preserving aspect ratio and centering the crop.
pub fn blit_cover_argb32(
    src: &[u32],
    src_w: u32,
    src_h: u32,
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return;
    }
    let expected_src = (src_w as usize).saturating_mul(src_h as usize);
    let expected_dst = (dst_w as usize)
        .saturating_mul(dst_h as usize)
        .saturating_mul(4);
    if src.len() < expected_src || dst.len() < expected_dst {
        return;
    }

    // Fast 1:1 path when dimensions match exactly.
    if src_w == dst_w && src_h == dst_h {
        for (chunk, &px) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src.iter()) {
            *chunk = px.to_le_bytes();
        }
        return;
    }

    let sw = f64::from(src_w);
    let sh = f64::from(src_h);
    let dw = f64::from(dst_w);
    let dh = f64::from(dst_h);

    // Uniform scale factor that covers the entire destination (no letterboxing).
    let scale = (dw / sw).max(dh / sh);
    let vis_w = dw / scale;
    let vis_h = dh / scale;
    let off_x = (sw - vis_w) * 0.5;
    let off_y = (sh - vis_h) * 0.5;

    let max_sx = (src_w - 1) as usize;
    let max_sy = (src_h - 1) as usize;
    let x_map: Vec<usize> = (0..dst_w)
        .map(|dx| {
            let sx = off_x + (f64::from(dx) + 0.5) / scale;
            (sx.floor().max(0.0) as usize).min(max_sx)
        })
        .collect();

    let row_bytes = dst_w as usize * 4;
    let src_stride = src_w as usize;
    for dy in 0..dst_h as usize {
        let sy = ((off_y + (dy as f64 + 0.5) / scale).floor().max(0.0) as usize).min(max_sy);
        let src_row = &src[sy * src_stride..(sy + 1) * src_stride];
        let dst_row = &mut dst[dy * row_bytes..(dy + 1) * row_bytes];
        for (chunk, &sx) in dst_row.as_chunks_mut::<4>().0.iter_mut().zip(&x_map) {
            *chunk = src_row[sx].to_le_bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{BlendMode, Cycle, CycleMode};

    #[test]
    fn pack_layouts() {
        let c = [1, 2, 3, 4];
        assert_eq!(PixelFormat::Rgba8.pack(c).to_ne_bytes(), [1, 2, 3, 4]);
        assert_eq!(PixelFormat::Argb32.pack(c), 0x0401_0203);
    }

    #[test]
    fn runs_cover_animated_pixels() {
        let mut mask = [false; MAX_COLORS];
        mask[5] = true;
        let runs = AnimatedRuns::new(&[5, 5, 0, 5, 0, 0, 5], &mask);
        assert_eq!(runs.runs, vec![(0, 2), (3, 4), (6, 7)]);
        assert_eq!(runs.covered(), 4);
    }

    #[test]
    fn incremental_matches_full_expansion() {
        let palette: Vec<Rgba> = (0..=255u8).map(|i| [i, 255 - i, i / 2, 255]).collect();
        let pixels: Vec<u8> = (0..64 * 48).map(|i| (i * 7 % 256) as u8).collect();
        let image = IndexedImage::new(64, 48, palette.clone(), pixels.clone()).unwrap();
        let cycles = [Cycle {
            name: None,
            start: 16,
            end: 40,
            rate_hz: 7.0,
            mode: CycleMode::Pingpong,
        }];
        let mut anim = Animator::new(&palette, &cycles, BlendMode::Blend);
        let mut r = Renderer::new(&image, &anim, PixelFormat::Rgba8);
        for step in 0..20 {
            anim.advance(0.037);
            let incremental = r.render(&anim).to_vec();
            let lut = build_lut(&anim.palette(), PixelFormat::Rgba8);
            let mut full = vec![0; pixels.len()];
            expand(&pixels, &lut, &mut full);
            assert_eq!(incremental, full, "frame {step}");
        }
        assert_eq!(r.frame_bytes().len(), pixels.len() * 4);
    }

    #[test]
    fn blit_cover_identity_copies_little_endian_argb32() {
        let src = [0xFF11_2233, 0xFF44_5566];
        let mut dst = [0u8; 8];
        blit_cover_argb32(&src, 2, 1, &mut dst, 2, 1);
        assert_eq!(dst, [0x33, 0x22, 0x11, 0xFF, 0x66, 0x55, 0x44, 0xFF]);
    }

    #[test]
    fn blit_cover_centers_crop_for_wider_destination() {
        let red = 0xFFFF_0000;
        let green = 0xFF00_FF00;
        let blue = 0xFF00_00FF;
        let src = [red, red, green, green, green, green, blue, blue];
        let mut dst = vec![0u8; 4 * 4 * 4];
        blit_cover_argb32(&src, 2, 4, &mut dst, 4, 4);
        for &chunk in dst.as_chunks::<4>().0 {
            assert_eq!(u32::from_le_bytes(chunk), green);
        }
    }

    #[test]
    fn blit_cover_zero_dimensions_are_noop() {
        let mut dst = [9u8; 4];
        blit_cover_argb32(&[0], 0, 1, &mut dst, 1, 1);
        assert_eq!(dst, [9u8; 4]);
    }
}
