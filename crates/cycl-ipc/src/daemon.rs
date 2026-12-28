//! Platform-free daemon playback controller and [`WallpaperHost`] trait.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, NaiveDateTime, Timelike};
use cycl_core::blend::PackPlayer;
use cycl_core::loader::EntryKind;
use cycl_core::pack::ClockTime;
use cycl_core::render::PixelFormat;
use cycl_core::schedule;
use cycl_core::{BlendMode, Bundle};

use crate::protocol::{
    ApplyRequest, ClockTickRequest, NextSchedule, OverrideState, ReloadRequest, Request, Response,
    SetRequest, StatusSnapshot,
};

/// Contract implemented by platform wallpaper hosts (e.g. `cyclpaper-wayland`).
pub trait WallpaperHost {
    fn handle(&mut self, request: Request) -> Response;
    fn should_stop(&self) -> bool;
}

/// Current local wall-clock time of day.
pub fn local_clock_now() -> ClockTime {
    let now = Local::now();
    ClockTime::from_hms(now.hour(), now.minute(), now.second().min(59))
        .unwrap_or_else(|| ClockTime::from_seconds(0))
}

/// Parses either a `ClockTime` (`HH:MM` / `HH:MM:SS`) or an ISO-8601 / RFC-3339 timestamp into
/// local time-of-day.
pub fn parse_clock_or_iso8601(s: &str) -> Result<ClockTime, String> {
    let s = s.trim();
    if let Ok(t) = s.parse::<ClockTime>() {
        return Ok(t);
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        let local = dt.with_timezone(&Local);
        return Ok(
            ClockTime::from_hms(local.hour(), local.minute(), local.second().min(59))
                .unwrap_or_else(|| ClockTime::from_seconds(0)),
        );
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Ok(
                ClockTime::from_hms(ndt.hour(), ndt.minute(), ndt.second().min(59))
                    .unwrap_or_else(|| ClockTime::from_seconds(0)),
            );
        }
    }
    Err(format!(
        "invalid time `{s}` (expected HH:MM[:SS] or ISO-8601 timestamp like 2026-06-01T17:30:00Z)"
    ))
}

#[derive(Debug, Clone)]
enum EngineOverride {
    None,
    Sticky,
    Ttl(Instant),
    ManualSet,
}

impl EngineOverride {
    fn is_active(&mut self, now: Instant) -> bool {
        match self {
            Self::None => false,
            Self::Sticky | Self::ManualSet => true,
            Self::Ttl(deadline) => {
                if now >= *deadline {
                    *self = Self::None;
                    false
                } else {
                    true
                }
            }
        }
    }

    fn to_state(&self, now: Instant) -> OverrideState {
        match self {
            Self::None => OverrideState::None,
            Self::Sticky => OverrideState::Sticky,
            Self::ManualSet => OverrideState::ManualSet,
            Self::Ttl(deadline) => {
                if now >= *deadline {
                    OverrideState::None
                } else {
                    OverrideState::Ttl {
                        remaining_ms: deadline.saturating_duration_since(now).as_millis() as u64,
                    }
                }
            }
        }
    }
}

/// Configuration for initializing a [`DaemonEngine`].
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub socket_path: PathBuf,
    pub initial_path: Option<PathBuf>,
    pub initial_variant: Option<String>,
    pub fps_cap: u32,
    pub pause_on_fullscreen: bool,
    pub pixel_format: PixelFormat,
}

/// Reusable daemon state machine wrapping [`PackPlayer`].
pub struct DaemonEngine {
    socket_path: PathBuf,
    fps_cap: u32,
    pause_on_fullscreen: bool,
    pixel_format: PixelFormat,
    occluded: bool,
    source_path: Option<PathBuf>,
    player: Option<PackPlayer>,
    override_mode: EngineOverride,
    stopping: bool,
}

impl DaemonEngine {
    pub fn new(cfg: DaemonConfig) -> Result<Self, cycl_core::Error> {
        let mut engine = Self {
            socket_path: cfg.socket_path,
            fps_cap: cfg.fps_cap.max(1),
            pause_on_fullscreen: cfg.pause_on_fullscreen,
            pixel_format: cfg.pixel_format,
            occluded: false,
            source_path: None,
            player: None,
            override_mode: EngineOverride::None,
            stopping: false,
        };
        if let Some(path) = cfg.initial_path {
            engine.load_path(&path, cfg.initial_variant.as_deref(), None, None)?;
        }
        Ok(engine)
    }

    pub fn fps_cap(&self) -> u32 {
        self.fps_cap
    }

    pub fn set_occluded(&mut self, occluded: bool) {
        self.occluded = occluded;
    }

    pub fn is_paused(&self) -> bool {
        (self.pause_on_fullscreen && self.occluded)
            || self.player.as_ref().is_none_or(PackPlayer::paused)
    }

    pub fn has_scene(&self) -> bool {
        self.player.is_some()
    }

    /// Advances playback accumulators and transitions by `dt_secs` unless paused or occluded.
    pub fn advance(&mut self, dt_secs: f64) {
        self.tick_ttl();
        if self.pause_on_fullscreen && self.occluded {
            return;
        }
        if let Some(player) = &mut self.player {
            player.advance(dt_secs);
        }
    }

    /// Expires TTL override if its deadline has passed, returning to clock mode if scheduled.
    pub fn tick_ttl(&mut self) {
        if let EngineOverride::Ttl(deadline) = self.override_mode
            && Instant::now() >= deadline
        {
            self.override_mode = EngineOverride::None;
            if let Some(player) = &mut self.player
                && player.has_schedule()
            {
                player.set_clock(local_clock_now());
            }
        }
    }

    /// Renders the current frame as `(width, height, packed_pixels)`.
    pub fn render(&mut self) -> Option<(u32, u32, &[u32])> {
        let player = self.player.as_mut()?;
        let (w, h) = (player.width(), player.height());
        let frame = player.render();
        Some((w, h, frame))
    }

    fn load_path(
        &mut self,
        path: &Path,
        variant: Option<&str>,
        preserve: Option<(f64, BlendMode, bool, Vec<f64>)>,
        clock_override: Option<ClockTime>,
    ) -> Result<(), cycl_core::Error> {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let bundle = Bundle::load(&canonical)?;
        let (speed, blend, paused, steps) = match preserve {
            Some((s, b, p, st)) => (s, b, p, Some(st)),
            None => {
                let default_blend = match &bundle {
                    Bundle::Scene(s) => s.manifest.blend_mode,
                    Bundle::Pack(p) => p
                        .variant(variant)
                        .map_or(BlendMode::Blend, |(_, s)| s.manifest.blend_mode),
                };
                (1.0, default_blend, false, None)
            }
        };
        let initial_clock = if variant.is_none() {
            Some(clock_override.unwrap_or_else(local_clock_now))
        } else {
            None
        };
        let mut player = PackPlayer::new(
            bundle,
            variant,
            initial_clock,
            speed,
            blend,
            true,
            self.pixel_format,
        )?;
        player.set_paused(paused);
        if let Some(st) = steps {
            player.set_steps(&st);
        }
        self.source_path = Some(canonical);
        self.player = Some(player);
        Ok(())
    }

    fn apply(&mut self, req: ApplyRequest) -> Result<StatusSnapshot, String> {
        if req.sticky && req.ttl_ms.is_some() {
            return Err("`sticky` and `ttl_ms` cannot be combined".into());
        }
        if let Some(path) = req.path {
            self.load_path(&path, req.variant.as_deref(), None, None)
                .map_err(|e| e.to_string())?;
        } else if let Some(variant) = req.variant.as_deref() {
            let player = self
                .player
                .as_mut()
                .ok_or_else(|| "no active pack or scene; pass a path to `apply`".to_owned())?;
            player
                .switch_variant_with_duration(variant, req.transition_ms)
                .map_err(|e| e.to_string())?;
        } else if let Some(player) = &mut self.player
            && player.has_schedule()
        {
            player.set_clock(local_clock_now());
        }

        self.override_mode = if req.sticky {
            EngineOverride::Sticky
        } else if let Some(ttl_ms) = req.ttl_ms {
            EngineOverride::Ttl(Instant::now() + Duration::from_millis(ttl_ms))
        } else {
            EngineOverride::None
        };

        Ok(self.status())
    }

    fn set(&mut self, req: SetRequest) -> Result<StatusSnapshot, String> {
        if let Some(phase) = req.phase
            && (!phase.is_finite() || !(0.0..1.0).contains(&phase))
        {
            return Err(format!("phase must be in [0.0, 1.0), got {phase}"));
        }
        if let Some(speed) = req.speed
            && (!speed.is_finite() || speed < 0.0)
        {
            return Err(format!("speed must be finite and >= 0.0, got {speed}"));
        }
        let player = self
            .player
            .as_mut()
            .ok_or_else(|| "no active pack or scene loaded".to_owned())?;

        if let Some(speed) = req.speed {
            player.set_speed(speed);
        }
        if let Some(blend) = req.blend {
            player.set_cycle_blend(blend);
        }
        if let Some(frame) = req.frame {
            player.seek_frame(frame);
        }
        if let Some(phase) = req.phase {
            player.set_phase(phase);
        }
        if let Some(step) = req.step {
            player.step_by(step);
        }
        if let Some(pause) = req.pause {
            player.set_paused(pause);
        }

        if !matches!(self.override_mode, EngineOverride::Sticky) {
            self.override_mode = EngineOverride::ManualSet;
        }
        Ok(self.status())
    }

    fn clock_tick(&mut self, req: ClockTickRequest) -> Result<StatusSnapshot, String> {
        let now_inst = Instant::now();
        if req.force {
            self.override_mode = EngineOverride::None;
        } else if self.override_mode.is_active(now_inst) {
            return Ok(self.status());
        }

        let Some(player) = &mut self.player else {
            return Ok(self.status());
        };
        if !player.has_schedule() {
            return Ok(self.status());
        }

        let clock_now = req.time.unwrap_or_else(local_clock_now);
        if let Some(transition_ms) = req.transition_ms {
            if let Bundle::Pack(pack) = player.bundle()
                && let Some(plan) =
                    schedule::resolve(&pack.manifest.schedule_hints.clock, clock_now)
            {
                let target = plan.variant;
                if player.current_variant() != Some(target.as_str()) {
                    player
                        .switch_variant_with_duration(&target, Some(transition_ms))
                        .map_err(|e| e.to_string())?;
                }
            }
        } else {
            player.set_clock(clock_now);
        }
        Ok(self.status())
    }

    fn reload(&mut self, req: ReloadRequest) -> Result<StatusSnapshot, String> {
        let Some(path) = self.source_path.clone() else {
            return Err("no active pack or scene to reload".into());
        };
        let (preserve, variant) = if req.hot {
            if let Some(player) = &self.player {
                let variant = player.current_variant().map(str::to_owned);
                let state = (
                    player.speed(),
                    player.cycle_blend(),
                    player.paused(),
                    player.steps(),
                );
                (Some(state), variant)
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        self.load_path(&path, variant.as_deref(), preserve, None)
            .map_err(|e| e.to_string())?;
        if !req.hot {
            self.override_mode = EngineOverride::None;
        }
        Ok(self.status())
    }

    pub fn status(&self) -> StatusSnapshot {
        let now_inst = Instant::now();
        let (
            title,
            kind,
            variant,
            available_variants,
            speed,
            blend,
            variant_blend,
            paused,
            phase,
            transitioning,
            next_schedule,
        ) = match &self.player {
            Some(p) => {
                let kind = match p.bundle() {
                    Bundle::Pack(_) => EntryKind::Pack,
                    Bundle::Scene(_) => EntryKind::Scene,
                };
                let next_schedule = match p.bundle() {
                    Bundle::Pack(pack) if !pack.manifest.schedule_hints.clock.is_empty() => {
                        let ref_clock = p.clock().unwrap_or_else(local_clock_now);
                        schedule::resolve(&pack.manifest.schedule_hints.clock, ref_clock).map(
                            |plan| NextSchedule {
                                variant: plan.next_variant,
                                at: plan.next_boundary,
                                secs_until: plan.secs_until_next,
                            },
                        )
                    }
                    _ => None,
                };
                (
                    Some(p.title()),
                    Some(kind),
                    p.current_variant().map(str::to_owned),
                    p.variant_names().into_iter().map(str::to_owned).collect(),
                    p.speed(),
                    p.cycle_blend(),
                    p.variant_blend(),
                    p.paused(),
                    p.phase(),
                    p.is_transitioning(),
                    next_schedule,
                )
            }
            None => (
                None,
                None,
                None,
                Vec::new(),
                1.0,
                BlendMode::Standard,
                true,
                false,
                0.0,
                false,
                None,
            ),
        };
        StatusSnapshot {
            pid: std::process::id(),
            socket: self.socket_path.clone(),
            path: self.source_path.clone(),
            title,
            kind,
            variant,
            available_variants,
            override_state: self.override_mode.to_state(now_inst),
            speed,
            blend,
            variant_blend,
            paused,
            phase,
            fps_cap: self.fps_cap,
            transitioning,
            next_schedule,
        }
    }
}

impl WallpaperHost for DaemonEngine {
    fn handle(&mut self, request: Request) -> Response {
        match request {
            Request::Apply(req) => match self.apply(req) {
                Ok(status_info) => Response::Ok { status_info },
                Err(message) => Response::Err { message },
            },
            Request::Set(req) => match self.set(req) {
                Ok(status_info) => Response::Ok { status_info },
                Err(message) => Response::Err { message },
            },
            Request::ClockTick(req) => match self.clock_tick(req) {
                Ok(status_info) => Response::Ok { status_info },
                Err(message) => Response::Err { message },
            },
            Request::Status => Response::Ok {
                status_info: self.status(),
            },
            Request::Reload(req) => match self.reload(req) {
                Ok(status_info) => Response::Ok { status_info },
                Err(message) => Response::Err { message },
            },
            Request::Stop => {
                self.stopping = true;
                Response::Stopping
            }
        }
    }

    fn should_stop(&self) -> bool {
        self.stopping
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cycl_core::image::IndexedImage;
    use cycl_core::manifest::{Cycle, CycleManifest, CycleMode, Version};
    use cycl_core::pack::{
        Curve, DEFAULT_VARIANTS_DIR, PackManifest, ScheduleHints, Transitions, VariantEntry,
    };
    use std::collections::BTreeMap;

    fn write_test_pack(dir: &Path) {
        let mut variants = BTreeMap::new();
        for (name, color) in [("dawn", [255, 180, 120, 255]), ("night", [10, 20, 40, 255])] {
            let vdir = dir.join("variants").join(name);
            std::fs::create_dir_all(&vdir).unwrap();
            let img = IndexedImage::new(
                2,
                2,
                vec![color, [100, 100, 100, 255], [200, 200, 200, 255]],
                vec![0, 1, 2, 0],
            )
            .unwrap();
            std::fs::write(vdir.join("scene.png"), img.encode().unwrap()).unwrap();
            let manifest = CycleManifest::new(vec![Cycle {
                name: Some("flow".into()),
                start: 1,
                end: 2,
                rate_hz: 2.0,
                mode: CycleMode::Forward,
            }]);
            std::fs::write(vdir.join("manifest.json"), manifest.to_json()).unwrap();
            variants.insert(name.to_owned(), VariantEntry::default());
        }
        let clock = [
            ("dawn".to_owned(), "06:00".parse().unwrap()),
            ("night".to_owned(), "20:00".parse().unwrap()),
        ]
        .into();
        let pack = PackManifest {
            schema: None,
            version: Version,
            pack: "test_pack".into(),
            title: Some("Test Pack".into()),
            default_variant: "dawn".into(),
            image: None,
            variants_dir: DEFAULT_VARIANTS_DIR.into(),
            variants,
            transitions: Transitions {
                default_duration_ms: 1000,
                curve: Curve::Linear,
                preserve_cycle_phase: true,
            },
            schedule_hints: ScheduleHints { clock },
        };
        std::fs::write(dir.join("pack.json"), pack.to_json()).unwrap();
    }

    #[test]
    fn engine_handles_apply_set_clock_reload_and_stop() {
        let tmp = tempfile::tempdir().unwrap();
        write_test_pack(tmp.path());

        let mut engine = DaemonEngine::new(DaemonConfig {
            socket_path: tmp.path().join("test.sock"),
            initial_path: Some(tmp.path().to_path_buf()),
            initial_variant: Some("dawn".into()),
            fps_cap: 60,
            pause_on_fullscreen: true,
            pixel_format: PixelFormat::Argb32,
        })
        .unwrap();

        // Sticky apply holds against ClockTick.
        let resp = engine.handle(Request::Apply(ApplyRequest {
            path: None,
            variant: Some("night".into()),
            transition_ms: Some(0),
            sticky: true,
            ttl_ms: None,
        }));
        let Response::Ok { status_info } = resp else {
            panic!("expected Ok, got {resp:?}");
        };
        assert_eq!(status_info.variant.as_deref(), Some("night"));
        assert_eq!(status_info.override_state, OverrideState::Sticky);

        // ClockTick at 08:00 (dawn) must NOT override sticky night.
        let Response::Ok { status_info } = engine.handle(Request::ClockTick(ClockTickRequest {
            time: Some("08:00".parse().unwrap()),
            transition_ms: None,
            force: false,
        })) else {
            panic!("expected Ok");
        };
        assert_eq!(status_info.variant.as_deref(), Some("night"));

        // Forced ClockTick clears sticky and switches to dawn.
        let Response::Ok { status_info } = engine.handle(Request::ClockTick(ClockTickRequest {
            time: Some("08:00".parse().unwrap()),
            transition_ms: None,
            force: true,
        })) else {
            panic!("expected Ok");
        };
        assert_eq!(status_info.variant.as_deref(), Some("dawn"));
        assert_eq!(status_info.override_state, OverrideState::None);

        // Set phase + pause engages ManualSet.
        let Response::Ok { status_info } = engine.handle(Request::Set(SetRequest {
            phase: Some(0.5),
            speed: Some(2.0),
            blend: Some(BlendMode::Blend),
            pause: Some(true),
            ..Default::default()
        })) else {
            panic!("expected Ok");
        };
        assert_eq!(status_info.override_state, OverrideState::ManualSet);
        assert!(status_info.paused);
        assert!((status_info.phase - 0.5).abs() < 1e-6);

        // Hot reload preserves phase and speed.
        let Response::Ok { status_info } =
            engine.handle(Request::Reload(ReloadRequest { hot: true }))
        else {
            panic!("expected Ok");
        };
        assert!((status_info.phase - 0.5).abs() < 1e-6);
        assert_eq!(status_info.speed, 2.0);

        // Stop marks engine as stopping.
        assert_eq!(engine.handle(Request::Stop), Response::Stopping);
        assert!(engine.should_stop());
    }

    #[test]
    fn parses_clock_and_iso8601() {
        assert_eq!(
            parse_clock_or_iso8601("17:30").unwrap().to_string(),
            "17:30"
        );
        assert_eq!(
            parse_clock_or_iso8601("2026-06-01T09:15:30")
                .unwrap()
                .to_string(),
            "09:15:30"
        );
        assert!(parse_clock_or_iso8601("2026-06-01T12:00:00Z").is_ok());
        assert!(parse_clock_or_iso8601("not-a-time").is_err());
    }
}
