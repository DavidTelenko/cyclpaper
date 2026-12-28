//! `cyclpaper-kde`: KDE Plasma 6 native wallpaper plugin host.
//!
//! Wraps [`cycl_ipc::DaemonEngine`] and [`cycl_ipc::IpcListener`] behind a minimal C ABI
//! (`include/cyclpaper_kde.h`) consumed by the Qt6/QML Plasma wallpaper plugin under `plasma/`.

pub mod ffi;
pub mod host;

pub use host::{KdeHost, KdeHostConfig};

#[cfg(test)]
mod tests {
    use std::ffi::{CStr, CString};
    use std::path::Path;
    use std::ptr;

    use cycl_core::image::IndexedImage;
    use cycl_core::manifest::{Cycle, CycleManifest, CycleMode};
    use cycl_ipc::{Request, Response, SetRequest, send};

    use crate::ffi::{
        CyclpaperKdeFrame, cyclpaper_kde_host_apply, cyclpaper_kde_host_fps_cap,
        cyclpaper_kde_host_free, cyclpaper_kde_host_ipc_active, cyclpaper_kde_host_is_paused,
        cyclpaper_kde_host_new, cyclpaper_kde_host_render, cyclpaper_kde_host_set_occluded,
        cyclpaper_kde_host_tick,
    };
    use crate::host::{KdeHost, KdeHostConfig};

    fn write_test_scene(dir: &Path) -> std::path::PathBuf {
        let img = IndexedImage::new(
            2,
            2,
            vec![[10, 20, 30, 255], [40, 50, 60, 255], [70, 80, 90, 255]],
            vec![0, 1, 2, 0],
        )
        .unwrap();
        std::fs::write(dir.join("scene.png"), img.encode().unwrap()).unwrap();
        let manifest = CycleManifest::new(vec![Cycle {
            name: Some("flow".into()),
            start: 1,
            end: 2,
            rate_hz: 4.0,
            mode: CycleMode::Forward,
        }]);
        let manifest_path = dir.join("manifest.json");
        std::fs::write(&manifest_path, manifest.to_json()).unwrap();
        manifest_path
    }

    #[test]
    fn host_renders_rgba8_and_handles_ipc_and_multi_monitor_socket_sharing() {
        let tmp = tempfile::tempdir().unwrap();
        let scene = write_test_scene(tmp.path());
        let sock = tmp.path().join("kde.sock");

        let mut primary = KdeHost::new(KdeHostConfig {
            initial_path: Some(scene.clone()),
            initial_variant: None,
            socket_path: Some(sock.clone()),
            fps_cap: 60,
            pause_on_fullscreen: true,
            enable_ipc: true,
        })
        .unwrap();
        assert!(primary.ipc_active());
        assert_eq!(primary.fps_cap(), 60);

        // Second monitor sharing the same socket path must degrade gracefully without failing.
        let secondary = KdeHost::new(KdeHostConfig {
            initial_path: Some(scene),
            initial_variant: None,
            socket_path: Some(sock.clone()),
            fps_cap: 60,
            pause_on_fullscreen: true,
            enable_ipc: true,
        })
        .unwrap();
        assert!(!secondary.ipc_active());

        // Render initial RGBA8 frame: pixel 0 is [10, 20, 30, 255].
        let (w, h, pixels) = primary.render().unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(pixels[0].to_ne_bytes(), [10, 20, 30, 255]);

        // Occlusion pauses playback when pause_on_fullscreen is enabled.
        primary.set_occluded(true);
        assert!(primary.is_paused());
        primary.set_occluded(false);
        assert!(!primary.is_paused());

        // IPC pause + stop roundtrip from a client thread.
        let sock_client = sock.clone();
        let client = std::thread::spawn(move || {
            let r1 = send(
                &sock_client,
                Request::Set(SetRequest {
                    pause: Some(true),
                    ..Default::default()
                }),
            )
            .unwrap();
            let r2 = send(&sock_client, Request::Stop).unwrap();
            (r1, r2)
        });

        let mut stopped = false;
        for _ in 0..200 {
            if !primary.tick(1.0 / 60.0) {
                stopped = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(stopped, "host should report stop after IPC Stop");
        let (r1, r2) = client.join().unwrap();
        assert!(matches!(r1, Response::Ok { .. }));
        assert_eq!(r2, Response::Stopping);
    }

    #[test]
    #[allow(unsafe_code)]
    fn ffi_lifecycle_and_error_reporting() {
        let tmp = tempfile::tempdir().unwrap();
        let scene = write_test_scene(tmp.path());
        let sock = tmp.path().join("ffi.sock");

        let c_scene = CString::new(scene.to_str().unwrap()).unwrap();
        let c_sock = CString::new(sock.to_str().unwrap()).unwrap();
        let mut err = [0 as std::ffi::c_char; 256];

        unsafe {
            let host = cyclpaper_kde_host_new(
                ptr::null(),
                ptr::null(),
                c_sock.as_ptr(),
                30,
                true,
                true,
                err.as_mut_ptr(),
                err.len(),
            );
            assert!(!host.is_null());
            assert!(cyclpaper_kde_host_ipc_active(host));
            assert_eq!(cyclpaper_kde_host_fps_cap(host), 30);

            // No scene loaded yet -> render returns false.
            let mut frame = CyclpaperKdeFrame {
                rgba: ptr::null(),
                width: 0,
                height: 0,
                stride: 0,
            };
            assert!(!cyclpaper_kde_host_render(host, &mut frame));

            // Apply valid scene via FFI.
            assert!(cyclpaper_kde_host_apply(
                host,
                c_scene.as_ptr(),
                ptr::null(),
                err.as_mut_ptr(),
                err.len(),
            ));
            assert!(cyclpaper_kde_host_tick(host, 0.016));
            assert!(cyclpaper_kde_host_render(host, &mut frame));
            assert_eq!(frame.width, 2);
            assert_eq!(frame.height, 2);
            assert_eq!(frame.stride, 8);
            assert!(!frame.rgba.is_null());
            let first_px = std::slice::from_raw_parts(frame.rgba, 4);
            assert_eq!(first_px, [10, 20, 30, 255]);

            cyclpaper_kde_host_set_occluded(host, true);
            assert!(cyclpaper_kde_host_is_paused(host));

            // Invalid path reports error into err_buf.
            let bad = CString::new("/nonexistent/cyclpaper/scene.json").unwrap();
            assert!(!cyclpaper_kde_host_apply(
                host,
                bad.as_ptr(),
                ptr::null(),
                err.as_mut_ptr(),
                err.len(),
            ));
            let err_msg = CStr::from_ptr(err.as_ptr()).to_str().unwrap();
            assert!(!err_msg.is_empty());

            cyclpaper_kde_host_free(host);
        }
    }
}
