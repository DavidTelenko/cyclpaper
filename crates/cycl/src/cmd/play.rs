//! Native preview window (winit + softbuffer, CPU presentation of `cycl-core` frames).
//!
//! Keys: `Space` pause, `B` toggle blend, `Left`/`Right` previous/next variant, `Esc`/`Q` quit.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use clap::Args as ClapArgs;
use cycl_core::render::{PixelFormat, Renderer};
use cycl_core::{Animator, BlendMode, Bundle, Scene};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

use super::Blend;
use crate::out::Output;

#[derive(ClapArgs)]
pub struct Args {
    path: PathBuf,
    /// Initial variant when playing a pack/archive.
    #[arg(long)]
    variant: Option<String>,
    /// Global rate multiplier.
    #[arg(long, default_value_t = 1.0)]
    speed: f64,
    /// Override the manifest blend mode.
    #[arg(long, value_enum)]
    blend: Option<Blend>,
    /// Maximum presentation rate.
    #[arg(long, default_value_t = 60)]
    fps_cap: u32,
    #[arg(long)]
    fullscreen: bool,
}

struct Player {
    name: Option<String>,
    scene: Scene,
    animator: Animator,
    renderer: Renderer,
}

impl Player {
    fn new(name: Option<&str>, scene: &Scene, speed: f64, blend: Option<BlendMode>) -> Self {
        let mut animator = scene.animator();
        animator.set_speed(speed);
        if let Some(b) = blend {
            animator.set_blend(b);
        }
        let renderer = Renderer::new(&scene.image, &animator, PixelFormat::Argb32);
        Self { name: name.map(str::to_owned), scene: scene.clone(), animator, renderer }
    }

    fn title(&self) -> String {
        let title = self.scene.manifest.title.as_deref().unwrap_or("cycl");
        match &self.name {
            Some(v) => format!("{title} [{v}]"),
            None => title.to_owned(),
        }
    }
}

struct App {
    bundle: Bundle,
    speed: f64,
    blend: Option<BlendMode>,
    frame_time: Duration,
    fullscreen: bool,
    player: Player,
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    last: Instant,
    next_frame: Instant,
}

impl App {
    fn switch_variant(&mut self, step: isize) {
        let Bundle::Pack(pack) = &self.bundle else { return };
        let names: Vec<&String> = pack.variants.keys().collect();
        let current = names.iter().position(|n| Some(n.as_str()) == self.player.name.as_deref()).unwrap_or(0);
        let next = names[(current as isize + step).rem_euclid(names.len() as isize) as usize];
        if let Some(scene) = pack.variants.get(next) {
            self.player = Player::new(Some(next), scene, self.speed, self.blend);
            if let Some(w) = &self.window {
                w.set_title(&self.player.title());
            }
        }
    }

    fn redraw(&mut self) {
        let (Some(window), Some(surface)) = (&self.window, &mut self.surface) else { return };
        let size = window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        if surface.resize(w, h).is_err() {
            return;
        }
        let now = Instant::now();
        self.player.animator.advance((now - self.last).as_secs_f64());
        self.last = now;
        let (sw, sh) = (self.player.renderer.width() as usize, self.player.renderer.height() as usize);
        let frame = self.player.renderer.render(&self.player.animator);
        let Ok(mut buffer) = surface.buffer_mut() else { return };
        let (dw, dh) = (size.width as usize, size.height as usize);
        // Nearest-neighbour scaling, letterboxed to preserve the aspect ratio.
        let scale = (dw as f64 / sw as f64).min(dh as f64 / sh as f64);
        let (tw, th) = (((sw as f64 * scale) as usize).clamp(1, dw), ((sh as f64 * scale) as usize).clamp(1, dh));
        let (ox, oy) = ((dw - tw) / 2, (dh - th) / 2);
        buffer.fill(0);
        for y in 0..th {
            let src = &frame[(y * sh / th) * sw..][..sw];
            let row = &mut buffer[(oy + y) * dw + ox..][..tw];
            for (x, px) in row.iter_mut().enumerate() {
                *px = src[x * sw / tw];
            }
        }
        let _ = buffer.present();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let image = &self.player.scene.image;
        let attrs = Window::default_attributes()
            .with_title(self.player.title())
            .with_inner_size(PhysicalSize::new(image.width, image.height))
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
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                match event.logical_key.as_ref() {
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Character("q") => event_loop.exit(),
                    Key::Named(NamedKey::Space) => {
                        let paused = self.player.animator.paused();
                        self.player.animator.set_paused(!paused);
                    }
                    Key::Character("b") => {
                        let blend = match self.player.animator.blend() {
                            BlendMode::Standard => BlendMode::Blend,
                            BlendMode::Blend => BlendMode::Standard,
                        };
                        self.player.animator.set_blend(blend);
                        self.blend = Some(blend);
                    }
                    Key::Named(NamedKey::ArrowRight) => self.switch_variant(1),
                    Key::Named(NamedKey::ArrowLeft) => self.switch_variant(-1),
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
    ensure!(args.speed.is_finite() && args.speed > 0.0, "--speed must be positive");
    let bundle = Bundle::load(&args.path)?;
    let blend = args.blend.map(Into::into);
    let (name, scene) = bundle.scene(args.variant.as_deref())?;
    let player = Player::new(name, scene, args.speed, blend);
    out.debug(|| format!("playing {}", player.title()));
    let event_loop = EventLoop::new()?;
    let mut app = App {
        bundle,
        speed: args.speed,
        blend,
        frame_time: Duration::from_secs_f64(1.0 / f64::from(args.fps_cap)),
        fullscreen: args.fullscreen,
        player,
        window: None,
        surface: None,
        last: Instant::now(),
        next_frame: Instant::now(),
    };
    event_loop.run_app(&mut app)?;
    Ok(ExitCode::SUCCESS)
}
