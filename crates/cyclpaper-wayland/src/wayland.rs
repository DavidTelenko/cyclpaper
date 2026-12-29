//! Wayland `wlr-layer-shell` + `wl_shm` wallpaper host event loop.

#[cfg(not(unix))]
pub fn run(_cfg: cycl_ipc::DaemonConfig, _verbose: bool, _quiet: bool) -> anyhow::Result<()> {
    anyhow::bail!("cyclpaper-wayland is only supported on Unix/Wayland systems")
}

#[cfg(unix)]
mod imp {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result};
    use cycl_core::render::blit_cover_argb32;
    use cycl_ipc::{DaemonConfig, DaemonEngine, IpcListener, WallpaperHost};
    use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
    use smithay_client_toolkit::output::{OutputHandler, OutputState};
    use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
    use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopSignal, ping};
    use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
    use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
    use smithay_client_toolkit::reexports::client::protocol::{wl_output, wl_shm, wl_surface};
    use smithay_client_toolkit::reexports::client::{Connection, Proxy, QueueHandle};
    use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
    use smithay_client_toolkit::shell::WaylandSurface;
    use smithay_client_toolkit::shell::wlr_layer::{
        Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
        LayerSurfaceConfigure,
    };
    use smithay_client_toolkit::shm::slot::SlotPool;
    use smithay_client_toolkit::shm::{Shm, ShmHandler};
    use smithay_client_toolkit::{
        delegate_compositor, delegate_layer, delegate_output, delegate_registry, delegate_shm,
        registry_handlers,
    };

    struct OutputWallpaper {
        output: wl_output::WlOutput,
        layer: LayerSurface,
        pool: Option<SlotPool>,
        width: u32,
        height: u32,
        configured: bool,
        frame_pending: bool,
        dirty: bool,
    }

    impl OutputWallpaper {
        fn new(
            output: wl_output::WlOutput,
            compositor: &CompositorState,
            layer_shell: &LayerShell,
            qh: &QueueHandle<WaylandHost>,
        ) -> Self {
            let surface = compositor.create_surface(qh);
            let layer = layer_shell.create_layer_surface(
                qh,
                surface,
                Layer::Background,
                Some("cyclpaper"),
                Some(&output),
            );
            layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            layer.commit();

            Self {
                output,
                layer,
                pool: None,
                width: 0,
                height: 0,
                configured: false,
                frame_pending: false,
                dirty: true,
            }
        }

        fn matches_surface(&self, surface: &wl_surface::WlSurface) -> bool {
            self.layer.wl_surface().id() == surface.id()
        }

        fn matches_output(&self, output: &wl_output::WlOutput) -> bool {
            self.output.id() == output.id()
        }

        fn draw(
            &mut self,
            shm: &Shm,
            qh: &QueueHandle<WaylandHost>,
            src: &[u32],
            src_w: u32,
            src_h: u32,
        ) {
            if !self.configured || self.width == 0 || self.height == 0 {
                return;
            }
            let stride = (self.width as i32).saturating_mul(4);
            let byte_len = (self.width as usize)
                .saturating_mul(self.height as usize)
                .saturating_mul(4);
            if byte_len == 0 {
                return;
            }
            // Double-buffer capacity in the slot pool so the compositor can hold the previous frame.
            let pool_size = byte_len.saturating_mul(2).max(4096);
            let pool = match &mut self.pool {
                Some(p) => p,
                slot => {
                    let Ok(created) = SlotPool::new(pool_size, shm) else {
                        return;
                    };
                    slot.insert(created)
                }
            };

            let Ok((buffer, canvas)) = pool.create_buffer(
                self.width as i32,
                self.height as i32,
                stride,
                wl_shm::Format::Xrgb8888,
            ) else {
                return;
            };

            blit_cover_argb32(src, src_w, src_h, canvas, self.width, self.height);

            let surface = self.layer.wl_surface();
            if buffer.attach_to(surface).is_err() {
                return;
            }
            surface.damage_buffer(0, 0, self.width as i32, self.height as i32);
            surface.frame(qh, surface.clone());
            surface.commit();
            self.frame_pending = true;
            self.dirty = false;
        }
    }

    struct WaylandHost {
        registry_state: RegistryState,
        compositor_state: CompositorState,
        output_state: OutputState,
        shm: Shm,
        layer_shell: LayerShell,
        qh: QueueHandle<Self>,
        loop_signal: LoopSignal,
        outputs: Vec<OutputWallpaper>,
        engine: DaemonEngine,
        ipc: IpcListener,
        last_tick: Instant,
        verbose: bool,
        stop_flag: Arc<AtomicBool>,
    }

    impl WaylandHost {
        fn mark_all_dirty(&mut self) {
            for out in &mut self.outputs {
                out.dirty = true;
            }
        }

        fn drain_ipc(&mut self) {
            let handled = self.ipc.drain(&mut self.engine);
            if handled > 0 {
                if self.verbose {
                    eprintln!("debug: handled {handled} IPC request(s)");
                }
                self.mark_all_dirty();
                if self.engine.should_stop() {
                    self.loop_signal.stop();
                }
            }
        }

        fn tick_and_draw(&mut self) {
            if self.stop_flag.load(Ordering::Acquire) || self.engine.should_stop() {
                self.loop_signal.stop();
                return;
            }

            // If every configured output is waiting on a compositor frame callback, the wallpaper
            // is likely occluded (e.g. fullscreen window) or compositor is throttled.
            let any_configured = self.outputs.iter().any(|o| o.configured);
            let any_ready = self
                .outputs
                .iter()
                .any(|o| o.configured && !o.frame_pending);
            self.engine.set_occluded(any_configured && !any_ready);

            let now = Instant::now();
            let dt = now.duration_since(self.last_tick).as_secs_f64();
            self.last_tick = now;

            self.engine.advance(dt);

            let need_draw = self
                .outputs
                .iter()
                .any(|o| o.configured && (!o.frame_pending || o.dirty));
            if !need_draw {
                return;
            }

            let Some((src_w, src_h, frame)) = self.engine.render() else {
                return;
            };
            let frame_copy: Vec<u32> = frame.to_vec();
            for out in &mut self.outputs {
                if out.configured && (!out.frame_pending || out.dirty) {
                    out.draw(&self.shm, &self.qh, &frame_copy, src_w, src_h);
                }
            }
        }
    }

    impl CompositorHandler for WaylandHost {
        fn scale_factor_changed(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            surface: &wl_surface::WlSurface,
            _new_factor: i32,
        ) {
            if let Some(out) = self.outputs.iter_mut().find(|o| o.matches_surface(surface)) {
                out.dirty = true;
            }
        }

        fn transform_changed(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            surface: &wl_surface::WlSurface,
            _new_transform: wl_output::Transform,
        ) {
            if let Some(out) = self.outputs.iter_mut().find(|o| o.matches_surface(surface)) {
                out.dirty = true;
            }
        }

        fn frame(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            surface: &wl_surface::WlSurface,
            _time: u32,
        ) {
            if let Some(out) = self.outputs.iter_mut().find(|o| o.matches_surface(surface)) {
                out.frame_pending = false;
            }
        }

        fn surface_enter(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _surface: &wl_surface::WlSurface,
            _output: &wl_output::WlOutput,
        ) {
        }

        fn surface_leave(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _surface: &wl_surface::WlSurface,
            _output: &wl_output::WlOutput,
        ) {
        }
    }

    impl OutputHandler for WaylandHost {
        fn output_state(&mut self) -> &mut OutputState {
            &mut self.output_state
        }

        fn new_output(
            &mut self,
            _conn: &Connection,
            qh: &QueueHandle<Self>,
            output: wl_output::WlOutput,
        ) {
            if self.outputs.iter().any(|o| o.matches_output(&output)) {
                return;
            }
            if self.verbose {
                eprintln!("debug: new Wayland output detected");
            }
            let wp = OutputWallpaper::new(output, &self.compositor_state, &self.layer_shell, qh);
            self.outputs.push(wp);
        }

        fn update_output(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            _output: wl_output::WlOutput,
        ) {
        }

        fn output_destroyed(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            output: wl_output::WlOutput,
        ) {
            self.outputs.retain(|o| !o.matches_output(&output));
        }
    }

    impl LayerShellHandler for WaylandHost {
        fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
            self.outputs
                .retain(|o| o.layer.wl_surface().id() != layer.wl_surface().id());
        }

        fn configure(
            &mut self,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
            layer: &LayerSurface,
            configure: LayerSurfaceConfigure,
            _serial: u32,
        ) {
            let Some(out) = self
                .outputs
                .iter_mut()
                .find(|o| o.layer.wl_surface().id() == layer.wl_surface().id())
            else {
                return;
            };
            let (w, h) = configure.new_size;
            if w > 0 && h > 0 && (out.width != w || out.height != h) {
                out.width = w;
                out.height = h;
                out.pool = None; // Reallocate pool for new dimensions.
            }
            out.configured = true;
            out.frame_pending = false;
            out.dirty = true;
            if self.verbose {
                eprintln!(
                    "debug: configured layer surface {}x{}",
                    out.width, out.height
                );
            }
        }
    }

    impl ShmHandler for WaylandHost {
        fn shm_state(&mut self) -> &mut Shm {
            &mut self.shm
        }
    }

    impl ProvidesRegistryState for WaylandHost {
        fn registry(&mut self) -> &mut RegistryState {
            &mut self.registry_state
        }

        registry_handlers![OutputState];
    }

    delegate_compositor!(WaylandHost);
    delegate_output!(WaylandHost);
    delegate_shm!(WaylandHost);
    delegate_layer!(WaylandHost);
    delegate_registry!(WaylandHost);

    pub fn run(cfg: DaemonConfig, verbose: bool, quiet: bool) -> Result<()> {
        let socket_path = cfg.socket_path.clone();
        let fps_cap = cfg.fps_cap.max(1);
        let engine = DaemonEngine::new(cfg).context("failed to initialize daemon engine")?;

        let conn = Connection::connect_to_env()
            .context("failed to connect to Wayland display (is WAYLAND_DISPLAY set?)")?;
        let (globals, event_queue) =
            registry_queue_init(&conn).context("failed to initialize Wayland registry")?;
        let qh = event_queue.handle();

        let compositor_state =
            CompositorState::bind(&globals, &qh).context("wl_compositor is not available")?;
        let layer_shell = LayerShell::bind(&globals, &qh)
            .context("zwlr_layer_shell_v1 is not available on this compositor")?;
        let shm = Shm::bind(&globals, &qh).context("wl_shm is not available")?;
        let output_state = OutputState::new(&globals, &qh);
        let registry_state = RegistryState::new(&globals);

        let mut event_loop: EventLoop<WaylandHost> =
            EventLoop::try_new().context("failed to create calloop event loop")?;
        let loop_handle = event_loop.handle();
        let loop_signal = event_loop.get_signal();

        let (ipc_ping, ipc_ping_source) =
            ping::make_ping().context("failed to create IPC wakeup ping")?;
        let ipc = IpcListener::bind(&socket_path, move || ipc_ping.ping())
            .with_context(|| format!("failed to bind IPC socket {}", socket_path.display()))?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_flag_sig = Arc::clone(&stop_flag);
        let sig_signal = loop_signal.clone();
        let _ = ctrlc::set_handler(move || {
            stop_flag_sig.store(true, Ordering::Release);
            sig_signal.stop();
        });

        WaylandSource::new(conn, event_queue)
            .insert(loop_handle.clone())
            .map_err(|e| anyhow::anyhow!("failed to insert Wayland source into event loop: {e}"))?;

        loop_handle
            .insert_source(ipc_ping_source, |(), (), host: &mut WaylandHost| {
                host.drain_ipc();
                host.tick_and_draw();
            })
            .map_err(|e| anyhow::anyhow!("failed to insert IPC ping source: {e}"))?;

        let frame_interval = Duration::from_secs_f64(1.0 / f64::from(fps_cap));
        loop_handle
            .insert_source(
                Timer::from_duration(frame_interval),
                move |_deadline, (), host: &mut WaylandHost| {
                    host.drain_ipc();
                    host.tick_and_draw();
                    TimeoutAction::ToDuration(frame_interval)
                },
            )
            .map_err(|e| anyhow::anyhow!("failed to insert frame timer: {e}"))?;

        let mut host = WaylandHost {
            registry_state,
            compositor_state,
            output_state,
            shm,
            layer_shell,
            qh,
            loop_signal,
            outputs: Vec::new(),
            engine,
            ipc,
            last_tick: Instant::now(),
            verbose,
            stop_flag,
        };

        // Create surfaces for any outputs already advertised during registry init.
        let existing: Vec<_> = host.output_state.outputs().collect();
        for output in existing {
            let wp =
                OutputWallpaper::new(output, &host.compositor_state, &host.layer_shell, &host.qh);
            host.outputs.push(wp);
        }

        if !quiet {
            eprintln!(
                "cyclpaper-wayland listening on {}",
                host.ipc.socket_path().display()
            );
        }

        event_loop
            .run(None, &mut host, |h| {
                h.drain_ipc();
            })
            .context("Wayland event loop failed")?;

        Ok(())
    }
}

#[cfg(unix)]
pub use imp::run;
