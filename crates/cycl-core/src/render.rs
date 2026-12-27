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
}
