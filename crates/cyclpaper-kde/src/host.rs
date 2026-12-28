//! Safe Rust host wrapping [`DaemonEngine`] and optional [`IpcListener`] for KDE Plasma.

use std::path::PathBuf;

use cycl_core::render::PixelFormat;
use cycl_ipc::{
    ApplyRequest, DaemonConfig, DaemonEngine, IpcError, IpcListener, Request, Response,
    WallpaperHost, default_socket_path,
};

/// Configuration for creating a [`KdeHost`].
#[derive(Debug, Clone)]
pub struct KdeHostConfig {
    pub initial_path: Option<PathBuf>,
    pub initial_variant: Option<String>,
    pub socket_path: Option<PathBuf>,
    pub fps_cap: u32,
    pub pause_on_fullscreen: bool,
    pub enable_ipc: bool,
}

/// Wallpaper host embedded inside a KDE Plasma `QQuickItem`.
pub struct KdeHost {
    engine: DaemonEngine,
    ipc: Option<IpcListener>,
}

impl KdeHost {
    /// Creates a new KDE wallpaper host.
    ///
    /// When `enable_ipc` is `true`, binds the configured (or default) IPC Unix socket. If another
    /// monitor's wallpaper instance or an external daemon already owns that socket, the host logs
    /// nothing fatal and continues rendering locally with IPC disabled.
    pub fn new(cfg: KdeHostConfig) -> Result<Self, String> {
        let socket_path = cfg.socket_path.unwrap_or_else(default_socket_path);
        let engine = DaemonEngine::new(DaemonConfig {
            socket_path: socket_path.clone(),
            initial_path: cfg.initial_path,
            initial_variant: cfg.initial_variant,
            fps_cap: cfg.fps_cap.max(1),
            pause_on_fullscreen: cfg.pause_on_fullscreen,
            pixel_format: PixelFormat::Rgba8,
        })
        .map_err(|e| e.to_string())?;

        let ipc = if cfg.enable_ipc {
            match IpcListener::bind(&socket_path, || {}) {
                Ok(listener) => Some(listener),
                Err(IpcError::AlreadyRunning { .. }) => None,
                Err(e) => return Err(e.to_string()),
            }
        } else {
            None
        };

        Ok(Self { engine, ipc })
    }

    /// Loads or switches pack/scene/variant from Plasma's wallpaper configuration UI.
    pub fn apply(&mut self, path: Option<PathBuf>, variant: Option<String>) -> Result<(), String> {
        let req = Request::Apply(ApplyRequest {
            path,
            variant,
            transition_ms: None,
            sticky: false,
            ttl_ms: None,
        });
        match self.engine.handle(req) {
            Response::Ok { .. } => Ok(()),
            Response::Err { message } => Err(message),
            Response::Stopping => Err("host is stopping".into()),
        }
    }

    /// Updates occlusion state (e.g. screen off, locked, or window hidden).
    pub fn set_occluded(&mut self, occluded: bool) {
        self.engine.set_occluded(occluded);
    }

    /// Drains queued IPC requests and advances playback by `dt_secs`.
    ///
    /// Returns `false` if a `Stop` IPC command was received.
    pub fn tick(&mut self, dt_secs: f64) -> bool {
        if let Some(ipc) = &self.ipc {
            ipc.drain(&mut self.engine);
        }
        if self.engine.should_stop() {
            return false;
        }
        let dt = if dt_secs.is_finite() && dt_secs >= 0.0 {
            dt_secs
        } else {
            0.0
        };
        self.engine.advance(dt);
        true
    }

    /// Renders the current frame as `(width, height, rgba8_packed_pixels)`.
    pub fn render(&mut self) -> Option<(u32, u32, &[u32])> {
        self.engine.render()
    }

    pub fn ipc_active(&self) -> bool {
        self.ipc.is_some()
    }

    pub fn fps_cap(&self) -> u32 {
        self.engine.fps_cap()
    }

    pub fn is_paused(&self) -> bool {
        self.engine.is_paused()
    }
}
