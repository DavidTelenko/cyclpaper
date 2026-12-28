//! CLUT rotation state machine.
//!
//! Semantics follow canvascycle (`palette.js`) bit-for-bit so its scenes can be used as parity
//! fixtures: cycle offsets are quantized to 1/100 step (`DFLOAT_MOD`), `blend` mode fades each
//! slot towards its predecessor by the fractional part (BlendShift), and `reverse` mirrors the
//! range around the rotation.
//!
//! Each cycle keeps its own step accumulator, so speed changes, pauses, explicit seeks and phase
//! preservation across variants never cause jumps.

use crate::image::{MAX_COLORS, Rgba};
use crate::manifest::{BlendMode, Cycle, CycleMode};

/// Sub-step precision used by canvascycle (`Palette.PRECISION`).
pub const PRECISION: f64 = 100.0;

#[derive(Debug, Clone, PartialEq)]
struct CycleState {
    start: usize,
    end: usize,
    rate_hz: f64,
    mode: CycleMode,
    /// Accumulated palette steps (unbounded; reduced modulo the period when sampled).
    steps: f64,
}

impl CycleState {
    fn size(&self) -> usize {
        self.end - self.start + 1
    }

    /// Length of one full loop in steps.
    fn period(&self) -> f64 {
        let size = self.size() as f64;
        match self.mode {
            CycleMode::Pingpong => size * 2.0,
            CycleMode::Forward | CycleMode::Reverse => size,
        }
    }

    fn active(&self) -> bool {
        self.rate_hz != 0.0
    }
}

/// Variable precision modulus (canvascycle `DFLOAT_MOD`), Euclidean for negative inputs.
fn dfloat_mod(a: f64, b: f64) -> f64 {
    (a * PRECISION).floor().rem_euclid((b * PRECISION).floor()) / PRECISION
}

/// Rotation amount in palette slots (fractional for blend) for an accumulated step count.
pub fn cycle_amount(steps: f64, size: usize, mode: CycleMode) -> f64 {
    let size = size as f64;
    match mode {
        CycleMode::Forward | CycleMode::Reverse => dfloat_mod(steps, size),
        CycleMode::Pingpong => {
            let amount = dfloat_mod(steps, size * 2.0);
            if amount >= size {
                size * 2.0 - amount
            } else {
                amount
            }
        }
    }
}

/// Linearly interpolates two RGBA colors by `t` in `[0.0, 1.0]`.
#[inline]
pub fn lerp_rgba(src: Rgba, dst: Rgba, t: f32) -> Rgba {
    if t <= 0.0 {
        return src;
    }
    if t >= 1.0 {
        return dst;
    }
    let mut out = src;
    for (o, (&s, &d)) in out.iter_mut().zip(src.iter().zip(dst.iter())) {
        let v = f32::from(s) + (f32::from(d) - f32::from(s)) * t;
        *o = v.round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// Fades `src` towards `dst` by `frame / 100`, flooring like canvascycle `fadeColor`.
fn fade(src: Rgba, dst: Rgba, frame: i32) -> Rgba {
    let mut out = src;
    for (o, (&s, &d)) in out.iter_mut().zip(src.iter().zip(dst.iter())) {
        let (s, d) = (i32::from(s), i32::from(d));
        // Result always lies between s and d, so it fits in u8.
        *o = (s + ((d - s) * frame).div_euclid(PRECISION as i32)) as u8;
    }
    out
}

/// Rotates `range` right by `amount` slots, optionally blending the fractional remainder.
fn shift(range: &mut [Rgba], amount: f64, blend: bool) {
    let size = range.len();
    range.rotate_right(amount.floor() as usize % size);
    if !blend {
        return;
    }
    let frame = ((amount - amount.floor()) * PRECISION).floor() as i32;
    if frame == 0 {
        return;
    }
    let mut shifted = [[0u8; 4]; MAX_COLORS];
    shifted[..size].copy_from_slice(range);
    for (i, slot) in range.iter_mut().enumerate() {
        *slot = fade(shifted[i], shifted[(i + size - 1) % size], frame);
    }
}

/// Palette animation state for one scene.
#[derive(Debug, Clone, PartialEq)]
pub struct Animator {
    base: [Rgba; MAX_COLORS],
    cycles: Vec<CycleState>,
    blend: BlendMode,
    speed: f64,
    paused: bool,
}

impl Animator {
    /// Creates an animator. Palettes shorter than 256 are padded with opaque black; empty or
    /// inverted ranges are ignored (validation reports them).
    pub fn new(palette: &[Rgba], cycles: &[Cycle], blend: BlendMode) -> Self {
        let mut base = [[0, 0, 0, u8::MAX]; MAX_COLORS];
        for (dst, src) in base.iter_mut().zip(palette) {
            *dst = *src;
        }
        let cycles = cycles
            .iter()
            .filter(|c| c.start <= c.end && c.rate_hz.is_finite())
            .map(|c| CycleState {
                start: usize::from(c.start),
                end: usize::from(c.end),
                rate_hz: c.rate_hz,
                mode: c.mode,
                steps: 0.0,
            })
            .collect();
        Self {
            base,
            cycles,
            blend,
            speed: 1.0,
            paused: false,
        }
    }

    pub fn blend(&self) -> BlendMode {
        self.blend
    }

    pub fn set_blend(&mut self, blend: BlendMode) {
        self.blend = blend;
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }

    pub fn set_speed(&mut self, speed: f64) {
        self.speed = if speed.is_finite() { speed } else { 1.0 };
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Advances all accumulators by `dt` seconds of wall time (no-op while paused).
    pub fn advance(&mut self, dt_secs: f64) {
        if self.paused || !dt_secs.is_finite() {
            return;
        }
        for c in &mut self.cycles {
            c.steps += dt_secs * c.rate_hz * self.speed;
        }
    }

    /// Positions every cycle as if `t_ms` milliseconds elapsed from zero at the current speed.
    /// Uses the canvascycle expression order for bit-exact parity.
    pub fn seek_ms(&mut self, t_ms: f64) {
        for c in &mut self.cycles {
            let rate = c.rate_hz * self.speed;
            c.steps = if rate == 0.0 {
                0.0
            } else {
                t_ms / (1000.0 / rate)
            };
        }
    }

    /// Positions every cycle at frame `frame` of a `fps` timeline.
    pub fn seek_frame(&mut self, frame: u64, fps: f64) {
        self.seek_ms(frame as f64 * 1000.0 / fps.max(f64::MIN_POSITIVE));
    }

    /// Sets each cycle to normalized phase `phase` of its loop (`[0, 1)`, wrapped).
    pub fn set_phase(&mut self, phase: f64) {
        let phase = phase.rem_euclid(1.0);
        for c in &mut self.cycles {
            c.steps = phase * c.period();
        }
    }

    /// Shifts every active cycle by `steps` palette slots.
    pub fn step_by(&mut self, steps: i64) {
        for c in self.cycles.iter_mut().filter(|c| c.active()) {
            c.steps += steps as f64;
        }
    }

    /// Accumulated steps per cycle (for phase preservation / hot reload).
    pub fn steps(&self) -> Vec<f64> {
        self.cycles.iter().map(|c| c.steps).collect()
    }

    /// Restores accumulators by position; extra values are ignored, missing ones keep state.
    pub fn set_steps(&mut self, steps: &[f64]) {
        for (c, s) in self.cycles.iter_mut().zip(steps) {
            c.steps = *s;
        }
    }

    /// Normalized phase of the first active cycle in `[0, 1)` (status reporting).
    pub fn phase(&self) -> f64 {
        self.cycles
            .iter()
            .find(|c| c.active())
            .map_or(0.0, |c| (c.steps / c.period()).rem_euclid(1.0))
    }

    /// Palette indices touched by active cycles.
    pub fn animated_indices(&self) -> [bool; MAX_COLORS] {
        let mut mask = [false; MAX_COLORS];
        for c in self.cycles.iter().filter(|c| c.active()) {
            mask[c.start..=c.end].fill(true);
        }
        mask
    }

    /// Unmodified base palette (padded to 256).
    pub fn base_palette(&self) -> &[Rgba; MAX_COLORS] {
        &self.base
    }

    /// Replaces the base palette in place while preserving cycle accumulators.
    pub fn set_base_palette(&mut self, palette: &[Rgba; MAX_COLORS]) {
        self.base = *palette;
    }

    /// Sets the base palette to the linear blend of `from` and `to` at `t` in `[0, 1]`.
    pub fn set_blended_base(&mut self, from: &[Rgba], to: &[Rgba], t: f32) {
        let t = t.clamp(0.0, 1.0);
        for (i, slot) in self.base.iter_mut().enumerate() {
            let a = from.get(i).copied().unwrap_or([0, 0, 0, u8::MAX]);
            let b = to.get(i).copied().unwrap_or([0, 0, 0, u8::MAX]);
            *slot = lerp_rgba(a, b, t);
        }
    }

    /// Computes the current palette.
    pub fn palette_into(&self, out: &mut [Rgba; MAX_COLORS]) {
        *out = self.base;
        let blend = self.blend == BlendMode::Blend;
        for c in self.cycles.iter().filter(|c| c.active()) {
            let range = &mut out[c.start..=c.end];
            let reverse = c.mode == CycleMode::Reverse;
            if reverse {
                range.reverse();
            }
            shift(range, cycle_amount(c.steps, c.size(), c.mode), blend);
            if reverse {
                range.reverse();
            }
        }
    }

    pub fn palette(&self) -> [Rgba; MAX_COLORS] {
        let mut out = [[0; 4]; MAX_COLORS];
        self.palette_into(&mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray_palette() -> Vec<Rgba> {
        (0..=255u8).map(|i| [i, i, i, 255]).collect()
    }

    fn cycle(start: u8, end: u8, rate_hz: f64, mode: CycleMode) -> Cycle {
        Cycle {
            name: None,
            start,
            end,
            rate_hz,
            mode,
        }
    }

    fn reds(p: &[Rgba]) -> Vec<u8> {
        p.iter().map(|c| c[0]).collect()
    }

    #[test]
    fn forward_rotates_right_one_slot_per_step() {
        let mut a = Animator::new(
            &gray_palette(),
            &[cycle(10, 13, 1.0, CycleMode::Forward)],
            BlendMode::Standard,
        );
        a.seek_ms(1000.0);
        assert_eq!(reds(&a.palette()[9..15]), vec![9, 13, 10, 11, 12, 14]);
        a.seek_ms(4000.0); // full loop
        assert_eq!(reds(&a.palette()[10..14]), vec![10, 11, 12, 13]);
    }

    #[test]
    fn reverse_rotates_left() {
        let mut a = Animator::new(
            &gray_palette(),
            &[cycle(10, 13, 1.0, CycleMode::Reverse)],
            BlendMode::Standard,
        );
        a.seek_ms(1000.0);
        assert_eq!(reds(&a.palette()[10..14]), vec![11, 12, 13, 10]);
    }

    #[test]
    fn pingpong_bounces() {
        let mut a = Animator::new(
            &gray_palette(),
            &[cycle(0, 3, 1.0, CycleMode::Pingpong)],
            BlendMode::Standard,
        );
        let offsets: Vec<u8> = (0..9)
            .map(|s| {
                a.seek_ms(f64::from(s) * 1000.0);
                // Index of original color 0 after rotation equals the shift amount.
                a.palette()[..4].iter().position(|c| c[0] == 0).unwrap() as u8
            })
            .collect();
        assert_eq!(offsets, vec![0, 1, 2, 3, 0, 3, 2, 1, 0]);
    }

    #[test]
    fn blend_fades_towards_predecessor() {
        let pal: Vec<Rgba> = vec![[0, 0, 0, 255], [100, 0, 0, 255], [200, 0, 0, 255]];
        let mut a = Animator::new(
            &pal,
            &[cycle(0, 2, 1.0, CycleMode::Forward)],
            BlendMode::Blend,
        );
        a.seek_ms(250.0);
        // slot i fades 25% towards slot i-1 (wrapping): 0→200, 100→0, 200→100.
        assert_eq!(reds(&a.palette()[..3]), vec![50, 75, 175]);
        a.set_blend(BlendMode::Standard);
        assert_eq!(reds(&a.palette()[..3]), vec![0, 100, 200]);
    }

    #[test]
    fn zero_rate_cycles_are_static_and_not_animated() {
        let a = Animator::new(
            &gray_palette(),
            &[cycle(5, 9, 0.0, CycleMode::Forward)],
            BlendMode::Standard,
        );
        assert_eq!(a.palette(), *a.base_palette());
        assert!(!a.animated_indices().iter().any(|&b| b));
    }

    #[test]
    fn advance_matches_seek_and_respects_pause_and_speed() {
        let cycles = [cycle(0, 15, 3.0, CycleMode::Forward)];
        let mut a = Animator::new(&gray_palette(), &cycles, BlendMode::Standard);
        let mut b = a.clone();
        for _ in 0..10 {
            a.advance(0.1);
        }
        b.seek_ms(1000.0);
        assert_eq!(a.palette(), b.palette());
        a.set_paused(true);
        a.advance(5.0);
        assert_eq!(a.palette(), b.palette());
        a.set_paused(false);
        a.set_speed(2.0);
        a.advance(0.5);
        b.seek_ms(2000.0);
        assert_eq!(a.palette(), b.palette());
    }

    #[test]
    fn phase_step_and_restore() {
        let cycles = [
            cycle(0, 9, 1.0, CycleMode::Forward),
            cycle(20, 24, 1.0, CycleMode::Pingpong),
        ];
        let mut a = Animator::new(&gray_palette(), &cycles, BlendMode::Standard);
        a.set_phase(0.5);
        assert_eq!(a.steps(), vec![5.0, 5.0]);
        assert!((a.phase() - 0.5).abs() < 1e-9);
        a.step_by(-6);
        assert_eq!(a.steps(), vec![-1.0, -1.0]);
        // Negative steps wrap instead of freezing.
        assert_eq!(a.palette()[0][0], 1);
        let mut b = Animator::new(&gray_palette(), &cycles, BlendMode::Standard);
        b.set_steps(&a.steps());
        assert_eq!(a.palette(), b.palette());
    }

    #[test]
    fn short_palettes_pad_black() {
        let a = Animator::new(&[[9, 9, 9, 9]], &[], BlendMode::Standard);
        assert_eq!(a.palette()[0], [9, 9, 9, 9]);
        assert_eq!(a.palette()[255], [0, 0, 0, 255]);
    }
}
