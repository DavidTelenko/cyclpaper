//! Native preview window (winit + softbuffer, CPU presentation of `cycl-core` frames).
//!
//! Hover the window to reveal the settings cogwheel (time-of-day slider, variant switcher,
//! play/pause, cycle blend & variant blend toggles).
//! Keys: `Space` pause, `B` toggle cycle blend, `V` toggle variant blend,
//! `Left`/`Right` previous/next variant, `Esc`/`Q` quit.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, ensure};
use clap::Args as ClapArgs;
use cycl_core::blend::PackPlayer;
use cycl_core::pack::ClockTime;
use cycl_core::render::PixelFormat;
use cycl_core::{BlendMode, Bundle};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

use super::Blend;
use super::play_ui::{HitTarget, UiLayout, UiState, draw_overlay};
use crate::out::Output;

const HOVER_HIDE_DELAY: Duration = Duration::from_secs(3);

#[derive(ClapArgs)]
pub struct Args {
    path: PathBuf,
    /// Initial variant when playing a pack/archive.
    #[arg(long)]
    variant: Option<String>,
    /// Global rate multiplier.
    #[arg(long, default_value_t = 1.0)]
    speed: f64,
    /// Override the cycle blend mode (defaults to `blend`).
    #[arg(long, value_enum)]
    blend: Option<Blend>,
    /// Disable variant blending (enabled by default).
    #[arg(long)]
    no_variant_blend: bool,
    /// Maximum presentation rate.
    #[arg(long, default_value_t = 60)]
    fps_cap: u32,
    #[arg(long)]
    fullscreen: bool,
}

/// Current local wall-clock time of day (falls back to UTC if `date` is unavailable).
fn local_clock_now() -> ClockTime {
    if let Ok(out) = Command::new("date").arg("+%H:%M:%S").output()
        && out.status.success()
        && let Ok(s) = std::str::from_utf8(&out.stdout)
        && let Ok(t) = s.trim().parse::<ClockTime>()
    {
        return t;
    }
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| {
        (d.as_secs() % u64::from(ClockTime::SECONDS_PER_DAY)) as u32
    });
    ClockTime::from_seconds(secs)
}

struct App {
    frame_time: Duration,
    fullscreen: bool,
    player: PackPlayer,
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    last: Instant,
    next_frame: Instant,
    // Hover / overlay UI state.
    cursor: Option<(i32, i32)>,
    cursor_inside: bool,
    last_mouse_move: Option<Instant>,
    panel_open: bool,
    dragging_slider: bool,
    live_clock: bool,
    clock_secs: f64,
    layout: UiLayout,
}

impl App {
    fn show_cog(&self) -> bool {
        self.panel_open
            || (self.cursor_inside
                && self
                    .last_mouse_move
                    .is_some_and(|t| t.elapsed() < HOVER_HIDE_DELAY))
    }

    fn update_title(&self) {
        if let Some(w) = &self.window {
            w.set_title(&self.player.title());
        }
    }

    fn current_clock(&self) -> ClockTime {
        self.player
            .clock()
            .unwrap_or_else(|| ClockTime::from_seconds(self.clock_secs as u32))
    }

    fn apply_slider(&mut self, px: i32) {
        if let Some(t) = self.layout.slider_time(px) {
            self.live_clock = false;
            self.clock_secs = f64::from(t.seconds());
            self.player.set_clock(t);
            self.update_title();
        }
    }

    fn handle_click(&mut self, px: i32, py: i32) {
        let hit = self
            .layout
            .hit_test(px, py, self.show_cog(), self.panel_open);
        match hit {
            Some(HitTarget::Cogwheel) => {
                self.panel_open = !self.panel_open;
                self.dragging_slider = false;
            }
            Some(HitTarget::PlayPause) => {
                let paused = self.player.paused();
                self.player.set_paused(!paused);
            }
            Some(HitTarget::CycleBlend) => {
                let next = match self.player.cycle_blend() {
                    BlendMode::Standard => BlendMode::Blend,
                    BlendMode::Blend => BlendMode::Standard,
                };
                self.player.set_cycle_blend(next);
            }
            Some(HitTarget::VariantBlend) => {
                let next = !self.player.variant_blend();
                self.player.set_variant_blend(next);
            }
            Some(HitTarget::TimeLive) => {
                self.live_clock = !self.live_clock;
                if self.live_clock {
                    let now = local_clock_now();
                    self.clock_secs = f64::from(now.seconds());
                    self.player.set_clock(now);
                    self.update_title();
                }
            }
            Some(HitTarget::TimeSlider) => {
                self.dragging_slider = true;
                self.apply_slider(px);
            }
            Some(HitTarget::PrevVariant) => {
                self.live_clock = false;
                self.player.step_variant(-1);
                self.update_title();
            }
            Some(HitTarget::NextVariant) => {
                self.live_clock = false;
                self.player.step_variant(1);
                self.update_title();
            }
            Some(HitTarget::PanelBody) => {}
            None => {
                if self.panel_open {
                    self.panel_open = false;
                    self.dragging_slider = false;
                }
            }
        }
    }

    fn redraw(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f64();
        self.last = now;

        if self.live_clock && self.player.has_schedule() && !self.player.paused() {
            self.clock_secs = (self.clock_secs + dt) % f64::from(ClockTime::SECONDS_PER_DAY);
            let next_clock = ClockTime::from_seconds(self.clock_secs as u32);
            if self.player.clock() != Some(next_clock) {
                self.player.set_clock(next_clock);
            }
        }
        self.player.advance(dt);

        let show_cog = self.show_cog();
        let clock = self.current_clock();
        let variant_label = self.player.current_variant().unwrap_or("").to_owned();
        let ui = UiState {
            paused: self.player.paused(),
            cycle_blend: self.player.cycle_blend() == BlendMode::Blend,
            variant_blend: self.player.variant_blend(),
            is_pack: self.player.is_pack(),
            has_schedule: self.player.has_schedule(),
            clock,
            live_clock: self.live_clock,
            variant_label: &variant_label,
            panel_open: self.panel_open,
            show_cog,
            cursor: self.cursor,
        };

        let (Some(window), Some(surface)) = (&self.window, &mut self.surface) else {
            return;
        };
        let size = window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };
        if surface.resize(w, h).is_err() {
            return;
        }
        let (sw, sh) = (self.player.width() as usize, self.player.height() as usize);
        let frame = self.player.render();
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };
        let (dw, dh) = (size.width as usize, size.height as usize);
        // Nearest-neighbour scaling, letterboxed to preserve the aspect ratio.
        let scale = (dw as f64 / sw as f64).min(dh as f64 / sh as f64);
        let (tw, th) = (
            ((sw as f64 * scale) as usize).clamp(1, dw),
            ((sh as f64 * scale) as usize).clamp(1, dh),
        );
        let (ox, oy) = ((dw - tw) / 2, (dh - th) / 2);
        buffer.fill(0);
        for y in 0..th {
            let src = &frame[(y * sh / th) * sw..][..sw];
            let row = &mut buffer[(oy + y) * dw + ox..][..tw];
            for (x, px) in row.iter_mut().enumerate() {
                *px = src[x * sw / tw];
            }
        }
        self.layout = draw_overlay(&mut buffer, dw, dh, &ui);
        let _ = buffer.present();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(self.player.title())
            .with_inner_size(PhysicalSize::new(self.player.width(), self.player.height()))
            .with_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None)));
        let Ok(window) = event_loop.create_window(attrs).map(Rc::new) else {
            event_loop.exit();
            return;
        };
        let Ok(context) = softbuffer::Context::new(window.clone()) else {
            event_loop.exit();
            return;
        };
        let Ok(surface) = softbuffer::Surface::new(&context, window.clone()) else {
            event_loop.exit();
            return;
        };
        self.surface = Some(surface);
        self.window = Some(window);
        self.last = Instant::now();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::CursorEntered { .. } => {
                self.cursor_inside = true;
                self.last_mouse_move = Some(Instant::now());
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor_inside = false;
                self.cursor = None;
                self.dragging_slider = false;
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = (position.x as i32, position.y as i32);
                self.cursor = Some((x, y));
                self.cursor_inside = true;
                self.last_mouse_move = Some(Instant::now());
                if self.dragging_slider {
                    self.apply_slider(x);
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if let Some((x, y)) = self.cursor {
                    self.handle_click(x, y);
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                self.dragging_slider = false;
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                match event.logical_key.as_ref() {
                    Key::Named(NamedKey::Escape) | Key::Character("q") => event_loop.exit(),
                    Key::Named(NamedKey::Space) => {
                        let paused = self.player.paused();
                        self.player.set_paused(!paused);
                    }
                    Key::Character("b") => {
                        let next = match self.player.cycle_blend() {
                            BlendMode::Standard => BlendMode::Blend,
                            BlendMode::Blend => BlendMode::Standard,
                        };
                        self.player.set_cycle_blend(next);
                    }
                    Key::Character("v") => {
                        let next = !self.player.variant_blend();
                        self.player.set_variant_blend(next);
                    }
                    Key::Named(NamedKey::ArrowRight) => {
                        self.live_clock = false;
                        self.player.step_variant(1);
                        self.update_title();
                    }
                    Key::Named(NamedKey::ArrowLeft) => {
                        self.live_clock = false;
                        self.player.step_variant(-1);
                        self.update_title();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if now >= self.next_frame {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            self.next_frame = now + self.frame_time;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_frame));
    }
}

pub fn run(out: &Output, args: Args) -> Result<ExitCode> {
    ensure!(args.fps_cap > 0, "--fps-cap must be positive");
    ensure!(
        args.speed.is_finite() && args.speed > 0.0,
        "--speed must be positive"
    );
    let bundle = Bundle::load(&args.path)?;
    // Both Cycle Blend (BlendShift) and Variant Blend are enabled by default.
    let cycle_blend = args.blend.map(Into::into).unwrap_or(BlendMode::Blend);
    let variant_blend = !args.no_variant_blend;
    let initial_clock = local_clock_now();
    let player = PackPlayer::new(
        bundle,
        args.variant.as_deref(),
        Some(initial_clock),
        args.speed,
        cycle_blend,
        variant_blend,
        PixelFormat::Argb32,
    )?;
    let live_clock = player.clock().is_some();
    let layout = UiLayout::compute(
        player.width() as i32,
        player.height() as i32,
        player.is_pack(),
        player.has_schedule(),
    );
    out.debug(|| format!("playing {}", player.title()));
    let event_loop = EventLoop::new()?;
    let mut app = App {
        frame_time: Duration::from_secs_f64(1.0 / f64::from(args.fps_cap)),
        fullscreen: args.fullscreen,
        player,
        window: None,
        surface: None,
        last: Instant::now(),
        next_frame: Instant::now(),
        cursor: None,
        cursor_inside: false,
        last_mouse_move: None,
        panel_open: false,
        dragging_slider: false,
        live_clock,
        clock_secs: f64::from(initial_clock.seconds()),
        layout,
    };
    event_loop.run_app(&mut app)?;
    Ok(ExitCode::SUCCESS)
}
