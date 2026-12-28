//! Variant blending and pack playback state machine.
//!
//! Automatically selects between two blending paths:
//! - **Palette-space fast path**: when both variants share identical pixel buffers and cycle
//!   definitions (e.g. `worlds` time-of-day packs), base palettes are linearly interpolated
//!   before running a single [`Animator`] + [`Renderer`].
//! - **RGBA pixel crossfade**: when pixel buffers or cycle definitions differ, both variants
//!   render independently (preserving cycle phase when configured) and their packed frames are
//!   blended per pixel.

use crate::Result;
use crate::animator::Animator;
use crate::loader::{Bundle, Pack, Scene};
use crate::manifest::BlendMode;
use crate::pack::{ClockTime, Curve};
use crate::render::{PixelFormat, Renderer};
use crate::schedule::{resolve, resolve_continuous};

/// Returns true when `a` and `b` can be blended in palette space without touching pixels.
pub fn can_palette_blend(a: &Scene, b: &Scene) -> bool {
    a.image.width == b.image.width
        && a.image.height == b.image.height
        && a.image.pixels == b.image.pixels
        && a.manifest.cycles == b.manifest.cycles
}

/// Blends two packed 32-bit frames (`Argb32` or `Rgba8`) channel-wise by `t` in `[0.0, 1.0]`.
pub fn blend_packed(a: &[u32], b: &[u32], t: f32, out: &mut [u32]) {
    let alpha = (t.clamp(0.0, 1.0) * 256.0).round() as u32;
    if alpha == 0 {
        out.copy_from_slice(a);
        return;
    }
    if alpha >= 256 {
        out.copy_from_slice(b);
        return;
    }
    let inv = 256 - alpha;
    const MASK: u32 = 0x00FF_00FF;
    for ((o, &pa), &pb) in out.iter_mut().zip(a).zip(b) {
        let lo = (((pa & MASK) * inv + (pb & MASK) * alpha + 0x0080_0080) >> 8) & MASK;
        let hi = (((pa >> 8) & MASK) * inv + ((pb >> 8) & MASK) * alpha + 0x0080_0080) & !MASK;
        *o = lo | hi;
    }
}

struct ActiveSlot {
    variant: String,
    animator: Animator,
    renderer: Renderer,
}

impl ActiveSlot {
    fn new(
        variant: String,
        scene: &Scene,
        speed: f64,
        cycle_blend: BlendMode,
        paused: bool,
        format: PixelFormat,
        preserve_steps: Option<&[f64]>,
    ) -> Self {
        let mut animator = scene.animator();
        animator.set_speed(speed);
        animator.set_blend(cycle_blend);
        animator.set_paused(paused);
        if let Some(steps) = preserve_steps {
            animator.set_steps(steps);
        }
        let renderer = Renderer::new(&scene.image, &animator, format);
        Self {
            variant,
            animator,
            renderer,
        }
    }
}

#[derive(Debug, Clone)]
struct Transition {
    from: String,
    to: String,
    elapsed_ms: f64,
    duration_ms: f64,
    curve: Curve,
}

impl Transition {
    fn factor(&self) -> f32 {
        if self.duration_ms <= 0.0 {
            1.0
        } else {
            self.curve
                .apply((self.elapsed_ms / self.duration_ms) as f32)
        }
    }
}

#[derive(Debug, Clone)]
enum PlaybackMode {
    /// Single mono-layer scene.
    Single,
    /// Pack following a 24h clock time.
    Clock(ClockTime),
    /// Pack pinned to a variant (with optional timed crossfade from the previous variant).
    Manual {
        current: String,
        transition: Option<Transition>,
    },
}

/// Unified player for a [`Bundle`] (single scene or multi-variant pack) with variant blending.
pub struct PackPlayer {
    bundle: Bundle,
    format: PixelFormat,
    speed: f64,
    cycle_blend: BlendMode,
    variant_blend: bool,
    paused: bool,
    mode: PlaybackMode,
    primary: ActiveSlot,
    secondary: Option<ActiveSlot>,
    /// Tracks the last palette-space blend applied to `primary` so static pixels stay cached.
    last_palette_blend: Option<(String, String, u32)>,
    /// Scratch buffer used only during RGBA pixel-space crossfades.
    blend_buf: Vec<u32>,
}

impl PackPlayer {
    /// Creates a player for `bundle`.
    ///
    /// When `initial_variant` is `None` and the pack defines `schedule_hints.clock`, starts in
    /// clock mode at `initial_clock` (when `Some`), otherwise starts on `default_variant`.
    pub fn new(
        bundle: Bundle,
        initial_variant: Option<&str>,
        initial_clock: Option<ClockTime>,
        speed: f64,
        cycle_blend: BlendMode,
        variant_blend: bool,
        format: PixelFormat,
    ) -> Result<Self> {
        let (mode, start_name, start_scene) = match &bundle {
            Bundle::Scene(scene) => {
                if let Some(v) = initial_variant {
                    bundle.scene(Some(v))?;
                }
                (PlaybackMode::Single, String::new(), scene)
            }
            Bundle::Pack(pack) => {
                if initial_variant.is_none()
                    && !pack.manifest.schedule_hints.clock.is_empty()
                    && let Some(clock) = initial_clock
                {
                    let name = resolve_continuous(&pack.manifest.schedule_hints.clock, clock)
                        .map(|s| s.from)
                        .unwrap_or_else(|| pack.manifest.default_variant.clone());
                    let scene = &pack.variants[&name];
                    (PlaybackMode::Clock(clock), name, scene)
                } else {
                    let (name, scene) = pack.variant(initial_variant)?;
                    (
                        PlaybackMode::Manual {
                            current: name.to_owned(),
                            transition: None,
                        },
                        name.to_owned(),
                        scene,
                    )
                }
            }
        };

        let primary = ActiveSlot::new(
            start_name,
            start_scene,
            speed,
            cycle_blend,
            false,
            format,
            None,
        );
        let pixel_count = start_scene.image.pixels.len();
        Ok(Self {
            bundle,
            format,
            speed,
            cycle_blend,
            variant_blend,
            paused: false,
            mode,
            primary,
            secondary: None,
            last_palette_blend: None,
            blend_buf: vec![0; pixel_count],
        })
    }

    pub fn width(&self) -> u32 {
        self.primary.renderer.width()
    }

    pub fn height(&self) -> u32 {
        self.primary.renderer.height()
    }

    pub fn is_pack(&self) -> bool {
        matches!(self.bundle, Bundle::Pack(_))
    }

    pub fn has_schedule(&self) -> bool {
        matches!(
            &self.bundle,
            Bundle::Pack(p) if !p.manifest.schedule_hints.clock.is_empty()
        )
    }

    pub fn bundle(&self) -> &Bundle {
        &self.bundle
    }

    pub fn fps_hint(&self) -> u32 {
        match &self.bundle {
            Bundle::Scene(s) => s.manifest.fps_hint,
            Bundle::Pack(p) => self
                .current_variant()
                .and_then(|v| p.variants.get(v))
                .map_or(crate::manifest::DEFAULT_FPS_HINT, |s| s.manifest.fps_hint),
        }
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }

    pub fn set_speed(&mut self, speed: f64) {
        self.speed = if speed.is_finite() { speed } else { 1.0 };
        self.primary.animator.set_speed(self.speed);
        if let Some(sec) = &mut self.secondary {
            sec.animator.set_speed(self.speed);
        }
    }

    pub fn seek_frame(&mut self, frame: u64) {
        let fps = f64::from(self.fps_hint().max(1));
        self.primary.animator.seek_frame(frame, fps);
        if let Some(sec) = &mut self.secondary {
            sec.animator.seek_frame(frame, fps);
        }
    }

    pub fn set_phase(&mut self, phase: f64) {
        self.primary.animator.set_phase(phase);
        if let Some(sec) = &mut self.secondary {
            sec.animator.set_phase(phase);
        }
    }

    pub fn step_by(&mut self, steps: i64) {
        self.primary.animator.step_by(steps);
        if let Some(sec) = &mut self.secondary {
            sec.animator.step_by(steps);
        }
    }

    pub fn phase(&self) -> f64 {
        self.primary.animator.phase()
    }

    pub fn steps(&self) -> Vec<f64> {
        self.primary.animator.steps()
    }

    pub fn set_steps(&mut self, steps: &[f64]) {
        self.primary.animator.set_steps(steps);
        if let Some(sec) = &mut self.secondary {
            sec.animator.set_steps(steps);
        }
    }

    pub fn is_transitioning(&self) -> bool {
        matches!(
            &self.mode,
            PlaybackMode::Manual {
                transition: Some(_),
                ..
            }
        )
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.primary.animator.set_paused(paused);
        if let Some(sec) = &mut self.secondary {
            sec.animator.set_paused(paused);
        }
    }

    pub fn cycle_blend(&self) -> BlendMode {
        self.cycle_blend
    }

    pub fn set_cycle_blend(&mut self, blend: BlendMode) {
        self.cycle_blend = blend;
        self.primary.animator.set_blend(blend);
        if let Some(sec) = &mut self.secondary {
            sec.animator.set_blend(blend);
        }
    }

    pub fn variant_blend(&self) -> bool {
        self.variant_blend
    }

    pub fn set_variant_blend(&mut self, enabled: bool) {
        self.variant_blend = enabled;
        if !enabled {
            if let PlaybackMode::Manual {
                current,
                transition,
            } = &mut self.mode
                && let Some(tr) = transition.take()
            {
                *current = tr.to;
            }
            self.secondary = None;
            self.last_palette_blend = None;
        }
    }

    pub fn clock(&self) -> Option<ClockTime> {
        match self.mode {
            PlaybackMode::Clock(t) => Some(t),
            _ => None,
        }
    }

    /// Switches into clock-following mode at `time` (no-op if the bundle has no clock schedule).
    pub fn set_clock(&mut self, time: ClockTime) {
        if self.has_schedule() {
            self.mode = PlaybackMode::Clock(time);
        }
    }

    pub fn variant_names(&self) -> Vec<&str> {
        match &self.bundle {
            Bundle::Pack(p) => p.variants.keys().map(String::as_str).collect(),
            Bundle::Scene(_) => Vec::new(),
        }
    }

    /// Currently active (or target) variant name for packs.
    pub fn current_variant(&self) -> Option<&str> {
        match &self.mode {
            PlaybackMode::Single => None,
            PlaybackMode::Clock(t) => {
                let Bundle::Pack(p) = &self.bundle else {
                    return None;
                };
                resolve(&p.manifest.schedule_hints.clock, *t).and_then(|plan| {
                    p.variants
                        .get_key_value(&plan.variant)
                        .map(|(k, _)| k.as_str())
                })
            }
            PlaybackMode::Manual { current, .. } => Some(current.as_str()),
        }
    }

    /// Switches to `name` with an optional transition duration override (`None` uses pack default).
    pub fn switch_variant_with_duration(
        &mut self,
        name: &str,
        duration_ms: Option<u64>,
    ) -> Result<()> {
        let Bundle::Pack(pack) = &self.bundle else {
            return Err(crate::Error::invalid(
                "scene",
                format!("`{name}`: variants are only available for packs"),
            ));
        };
        if !pack.variants.contains_key(name) {
            return Err(crate::Error::invalid(
                &pack.location,
                format!(
                    "unknown variant `{name}` (available: {})",
                    pack.variants.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
        let from = self.current_variant().map(str::to_owned);
        let duration_ms = duration_ms.unwrap_or(pack.manifest.transitions.default_duration_ms);
        let curve = pack.manifest.transitions.curve;
        let transition = if self.variant_blend
            && duration_ms > 0
            && let Some(from) = from
            && from != name
        {
            Some(Transition {
                from,
                to: name.to_owned(),
                elapsed_ms: 0.0,
                duration_ms: duration_ms as f64,
                curve,
            })
        } else {
            None
        };
        self.mode = PlaybackMode::Manual {
            current: name.to_owned(),
            transition,
        };
        Ok(())
    }

    /// Switches to `name` (with a timed crossfade when `variant_blend` is enabled).
    pub fn switch_variant(&mut self, name: &str) {
        let _ = self.switch_variant_with_duration(name, None);
    }

    /// Steps to the next (`+1`) or previous (`-1`) variant in sorted order.
    pub fn step_variant(&mut self, step: isize) {
        let names: Vec<String> = self
            .variant_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        if names.is_empty() {
            return;
        }
        let current = self
            .current_variant()
            .and_then(|cur| names.iter().position(|n| n == cur))
            .unwrap_or(0);
        let next = &names[(current as isize + step).rem_euclid(names.len() as isize) as usize];
        self.switch_variant(next);
    }

    pub fn title(&self) -> String {
        match &self.bundle {
            Bundle::Scene(s) => s.manifest.title.as_deref().unwrap_or("cycl").to_owned(),
            Bundle::Pack(p) => {
                let base = p.manifest.title.as_deref().unwrap_or(&p.manifest.pack);
                match &self.mode {
                    PlaybackMode::Clock(t) => format!("{base} [{t}]"),
                    PlaybackMode::Manual { current, .. } => format!("{base} [{current}]"),
                    PlaybackMode::Single => base.to_owned(),
                }
            }
        }
    }

    /// Advances cycle accumulators and any active timed variant transition.
    pub fn advance(&mut self, dt_secs: f64) {
        if self.paused || !dt_secs.is_finite() || dt_secs < 0.0 {
            return;
        }
        self.primary.animator.advance(dt_secs);
        if let Some(sec) = &mut self.secondary {
            sec.animator.advance(dt_secs);
        }
        if let PlaybackMode::Manual {
            current,
            transition,
        } = &mut self.mode
            && let Some(tr) = transition
        {
            tr.elapsed_ms += dt_secs * 1000.0;
            if tr.elapsed_ms >= tr.duration_ms {
                *current = tr.to.clone();
                *transition = None;
            }
        }
    }

    /// Resolves the `(from, to, t)` pair to display for the current frame.
    fn active_blend<'a>(&'a self, pack: &'a Pack) -> (&'a str, &'a str, f32) {
        match &self.mode {
            PlaybackMode::Single => ("", "", 0.0),
            PlaybackMode::Clock(t) => {
                if self.variant_blend
                    && let Some(sample) =
                        resolve_continuous(&pack.manifest.schedule_hints.clock, *t)
                {
                    let from = pack
                        .variants
                        .get_key_value(&sample.from)
                        .map(|(k, _)| k.as_str())
                        .unwrap_or(pack.manifest.default_variant.as_str());
                    let to = pack
                        .variants
                        .get_key_value(&sample.to)
                        .map(|(k, _)| k.as_str())
                        .unwrap_or(from);
                    (from, to, sample.t)
                } else if let Some(plan) = resolve(&pack.manifest.schedule_hints.clock, *t) {
                    let v = pack
                        .variants
                        .get_key_value(&plan.variant)
                        .map(|(k, _)| k.as_str())
                        .unwrap_or(pack.manifest.default_variant.as_str());
                    (v, v, 0.0)
                } else {
                    let v = pack.manifest.default_variant.as_str();
                    (v, v, 0.0)
                }
            }
            PlaybackMode::Manual {
                current,
                transition,
            } => {
                if self.variant_blend
                    && let Some(tr) = transition
                {
                    (tr.from.as_str(), tr.to.as_str(), tr.factor())
                } else {
                    (current.as_str(), current.as_str(), 0.0)
                }
            }
        }
    }

    /// Renders the current frame into a packed buffer (`PixelFormat`).
    pub fn render(&mut self) -> &[u32] {
        let Bundle::Pack(pack) = &self.bundle else {
            return self.primary.renderer.render(&self.primary.animator);
        };
        let (from_s, to_s, t) = self.active_blend(pack);
        let from_name = from_s.to_owned();
        let to_name = to_s.to_owned();
        let preserve = pack.manifest.transitions.preserve_cycle_phase;
        let from_scene = &pack.variants[&from_name];
        let to_scene = &pack.variants[&to_name];

        // Single variant (no active blend).
        if from_name == to_name || t <= 0.0 || t >= 1.0 {
            let target_name = if t >= 1.0 { &to_name } else { &from_name };
            let target_scene = &pack.variants[target_name];
            self.secondary = None;
            let key = (target_name.clone(), target_name.clone(), 0u32);
            if self.primary.variant != *target_name {
                if can_palette_blend(&pack.variants[&self.primary.variant], target_scene) {
                    self.primary.variant = target_name.clone();
                    self.primary.animator.set_blended_base(
                        &target_scene.image.palette,
                        &target_scene.image.palette,
                        0.0,
                    );
                    self.primary.renderer.invalidate();
                } else {
                    let steps = preserve.then(|| self.primary.animator.steps());
                    self.primary = ActiveSlot::new(
                        target_name.clone(),
                        target_scene,
                        self.speed,
                        self.cycle_blend,
                        self.paused,
                        self.format,
                        steps.as_deref(),
                    );
                }
                self.last_palette_blend = Some(key);
            } else if self.last_palette_blend.as_ref() != Some(&key) {
                self.primary.animator.set_blended_base(
                    &target_scene.image.palette,
                    &target_scene.image.palette,
                    0.0,
                );
                self.primary.renderer.invalidate();
                self.last_palette_blend = Some(key);
            }
            return self.primary.renderer.render(&self.primary.animator);
        }

        // Fast path: palette-space blending when pixels & cycles match.
        if can_palette_blend(from_scene, to_scene) {
            self.secondary = None;
            if self.primary.variant != from_name
                && !can_palette_blend(&pack.variants[&self.primary.variant], from_scene)
            {
                let steps = preserve.then(|| self.primary.animator.steps());
                self.primary = ActiveSlot::new(
                    from_name.clone(),
                    from_scene,
                    self.speed,
                    self.cycle_blend,
                    self.paused,
                    self.format,
                    steps.as_deref(),
                );
            } else {
                self.primary.variant = from_name.clone();
            }
            let key = (from_name, to_name, t.to_bits());
            if self.last_palette_blend.as_ref() != Some(&key) {
                self.primary.animator.set_blended_base(
                    &from_scene.image.palette,
                    &to_scene.image.palette,
                    t,
                );
                self.primary.renderer.invalidate();
                self.last_palette_blend = Some(key);
            }
            return self.primary.renderer.render(&self.primary.animator);
        }

        // Fallback: RGBA pixel-space crossfade between two independent renderers.
        self.last_palette_blend = None;
        if self.primary.variant != from_name {
            let steps = preserve.then(|| self.primary.animator.steps());
            self.primary = ActiveSlot::new(
                from_name.clone(),
                from_scene,
                self.speed,
                self.cycle_blend,
                self.paused,
                self.format,
                steps.as_deref(),
            );
        }
        let need_sec = self.secondary.as_ref().is_none_or(|s| s.variant != to_name);
        if need_sec {
            let steps = preserve.then(|| self.primary.animator.steps());
            self.secondary = Some(ActiveSlot::new(
                to_name,
                to_scene,
                self.speed,
                self.cycle_blend,
                self.paused,
                self.format,
                steps.as_deref(),
            ));
        }
        let fa = self.primary.renderer.render(&self.primary.animator);
        let sec = self.secondary.as_mut().expect("secondary slot initialized");
        let fb = sec.renderer.render(&sec.animator);
        if self.blend_buf.len() != fa.len() {
            self.blend_buf.resize(fa.len(), 0);
        }
        blend_packed(fa, fb, t, &mut self.blend_buf);
        &self.blend_buf
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::image::IndexedImage;
    use crate::manifest::{Cycle, CycleManifest, CycleMode, Version};
    use crate::pack::{
        DEFAULT_VARIANTS_DIR, PackManifest, ScheduleHints, Transitions, VariantEntry,
    };

    fn make_scene(palette: Vec<[u8; 4]>, pixels: Vec<u8>, cycles: Vec<Cycle>) -> Scene {
        Scene {
            manifest: CycleManifest::new(cycles),
            image: IndexedImage::new(2, 1, palette, pixels).unwrap(),
            location: "test".into(),
        }
    }

    fn make_pack(variants: BTreeMap<String, Scene>, clock: BTreeMap<String, ClockTime>) -> Bundle {
        let default_variant = variants.keys().next().unwrap().clone();
        let entries = variants
            .keys()
            .map(|k| (k.clone(), VariantEntry::default()))
            .collect();
        Bundle::Pack(Pack {
            manifest: PackManifest {
                schema: None,
                version: Version,
                pack: "test".into(),
                title: Some("Test".into()),
                default_variant,
                image: None,
                variants_dir: DEFAULT_VARIANTS_DIR.into(),
                variants: entries,
                transitions: Transitions {
                    default_duration_ms: 1000,
                    curve: Curve::Linear,
                    preserve_cycle_phase: true,
                },
                schedule_hints: ScheduleHints { clock },
            },
            variants,
            location: "test".into(),
        })
    }

    #[test]
    fn blend_packed_interpolates_all_channels() {
        let a = [PixelFormat::Argb32.pack([0, 100, 200, 255])];
        let b = [PixelFormat::Argb32.pack([100, 200, 0, 255])];
        let mut out = [0u32];
        blend_packed(&a, &b, 0.5, &mut out);
        assert_eq!(out[0], PixelFormat::Argb32.pack([50, 150, 100, 255]));
        blend_packed(&a, &b, 0.0, &mut out);
        assert_eq!(out[0], a[0]);
        blend_packed(&a, &b, 1.0, &mut out);
        assert_eq!(out[0], b[0]);
    }

    #[test]
    fn palette_space_clock_blend_matches_midpoint() {
        let mut variants = BTreeMap::new();
        variants.insert(
            "a".into(),
            make_scene(vec![[0, 0, 0, 255], [0, 100, 200, 255]], vec![0, 1], vec![]),
        );
        variants.insert(
            "b".into(),
            make_scene(
                vec![[100, 0, 0, 255], [100, 200, 0, 255]],
                vec![0, 1],
                vec![],
            ),
        );
        let clock = [
            ("a".into(), "06:00".parse().unwrap()),
            ("b".into(), "18:00".parse().unwrap()),
        ]
        .into();
        let mut player = PackPlayer::new(
            make_pack(variants, clock),
            None,
            Some("12:00".parse().unwrap()),
            1.0,
            BlendMode::Blend,
            true,
            PixelFormat::Argb32,
        )
        .unwrap();
        let frame = player.render();
        assert_eq!(frame[0], PixelFormat::Argb32.pack([50, 0, 0, 255]));
        assert_eq!(frame[1], PixelFormat::Argb32.pack([50, 150, 100, 255]));
        assert!(
            player.secondary.is_none(),
            "should use palette-space fast path"
        );

        // Disabling variant blend snaps to `a` (active at 12:00).
        player.set_variant_blend(false);
        let snapped = player.render();
        assert_eq!(snapped[0], PixelFormat::Argb32.pack([0, 0, 0, 255]));
    }

    #[test]
    fn pixel_space_fallback_crossfades_different_pixels_on_manual_switch() {
        let mut variants = BTreeMap::new();
        variants.insert(
            "a".into(),
            make_scene(
                vec![[0, 0, 0, 255], [200, 0, 0, 255]],
                vec![0, 1],
                vec![Cycle {
                    name: None,
                    start: 0,
                    end: 1,
                    rate_hz: 0.0,
                    mode: CycleMode::Forward,
                }],
            ),
        );
        variants.insert(
            "b".into(),
            make_scene(
                vec![[0, 0, 0, 255], [0, 200, 0, 255]],
                vec![1, 0], // different pixel buffer!
                vec![],
            ),
        );
        let mut player = PackPlayer::new(
            make_pack(variants, BTreeMap::new()),
            Some("a"),
            None,
            1.0,
            BlendMode::Blend,
            true,
            PixelFormat::Argb32,
        )
        .unwrap();
        assert_eq!(
            player.render()[1],
            PixelFormat::Argb32.pack([200, 0, 0, 255])
        );
        player.switch_variant("b");
        player.advance(0.5); // half of 1000ms linear transition
        let mid = player.render().to_vec();
        assert!(
            player.secondary.is_some(),
            "should use pixel-space fallback"
        );
        assert_eq!(mid[0], PixelFormat::Argb32.pack([0, 100, 0, 255]));
        assert_eq!(mid[1], PixelFormat::Argb32.pack([100, 0, 0, 255]));
        player.advance(0.6); // completes transition
        let end = player.render();
        assert_eq!(end[0], PixelFormat::Argb32.pack([0, 200, 0, 255]));
        assert_eq!(end[1], PixelFormat::Argb32.pack([0, 0, 0, 255]));
    }

    #[test]
    fn speed_seek_phase_step_and_duration_override() {
        let mut variants = BTreeMap::new();
        variants.insert(
            "a".into(),
            make_scene(
                vec![[0, 0, 0, 255], [200, 0, 0, 255]],
                vec![0, 1],
                vec![Cycle {
                    name: None,
                    start: 0,
                    end: 1,
                    rate_hz: 2.0,
                    mode: CycleMode::Forward,
                }],
            ),
        );
        variants.insert(
            "b".into(),
            make_scene(vec![[0, 0, 0, 255], [0, 200, 0, 255]], vec![0, 1], vec![]),
        );
        let mut player = PackPlayer::new(
            make_pack(variants, BTreeMap::new()),
            Some("a"),
            None,
            1.0,
            BlendMode::Standard,
            true,
            PixelFormat::Argb32,
        )
        .unwrap();

        player.set_speed(2.5);
        assert_eq!(player.speed(), 2.5);
        player.set_phase(0.5);
        assert!((player.phase() - 0.5).abs() < 1e-9);
        let saved = player.steps();
        player.step_by(3);
        assert_ne!(player.steps(), saved);
        player.set_steps(&saved);
        assert_eq!(player.steps(), saved);
        player.seek_frame(30);
        assert!(player.steps()[0] > 0.0);

        assert!(
            player
                .switch_variant_with_duration("missing", None)
                .is_err()
        );
        player.switch_variant_with_duration("b", Some(200)).unwrap();
        assert!(player.is_transitioning());
        player.advance(0.25);
        assert!(!player.is_transitioning());
        assert_eq!(player.current_variant(), Some("b"));
    }
}
