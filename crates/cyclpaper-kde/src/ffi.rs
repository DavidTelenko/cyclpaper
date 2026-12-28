//! C ABI exports for the Qt6/QML Plasma wallpaper plugin (`include/cyclpaper_kde.h`).

#![allow(unsafe_code)]

use std::ffi::{CStr, c_char};
use std::path::PathBuf;
use std::ptr;

use crate::host::{KdeHost, KdeHostConfig};

/// Opaque handle to a [`KdeHost`] instance.
pub struct CyclpaperKdeHost(KdeHost);

/// Borrowed view of the latest RGBA8 frame rendered by [`CyclpaperKdeHost`].
#[repr(C)]
pub struct CyclpaperKdeFrame {
    pub rgba: *const u8,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

unsafe fn optional_cstr(ptr: *const c_char) -> Result<Option<String>, String> {
    if ptr.is_null() {
        return Ok(None);
    }
    let s = unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|_| "invalid UTF-8 string argument".to_owned())?;
    if s.is_empty() {
        Ok(None)
    } else {
        Ok(Some(s.to_owned()))
    }
}

unsafe fn write_err(err_buf: *mut c_char, err_len: usize, msg: &str) {
    if err_buf.is_null() || err_len == 0 {
        return;
    }
    let bytes = msg.as_bytes();
    let copy_len = bytes.len().min(err_len - 1);
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), err_buf.cast::<u8>(), copy_len);
        *err_buf.add(copy_len) = 0;
    }
}

/// Creates a new KDE wallpaper host. Returns `NULL` on error and writes a message to `err_buf`.
///
/// # Safety
/// Pointer arguments must be either `NULL` or valid NUL-terminated UTF-8 strings; `err_buf` must
/// be writable for `err_len` bytes when non-`NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyclpaper_kde_host_new(
    path: *const c_char,
    variant: *const c_char,
    socket_path: *const c_char,
    fps_cap: u32,
    pause_on_fullscreen: bool,
    enable_ipc: bool,
    err_buf: *mut c_char,
    err_len: usize,
) -> *mut CyclpaperKdeHost {
    let parsed = (|| -> Result<KdeHostConfig, String> {
        let initial_path = unsafe { optional_cstr(path)? }.map(PathBuf::from);
        let initial_variant = unsafe { optional_cstr(variant)? };
        let socket_path = unsafe { optional_cstr(socket_path)? }.map(PathBuf::from);
        Ok(KdeHostConfig {
            initial_path,
            initial_variant,
            socket_path,
            fps_cap,
            pause_on_fullscreen,
            enable_ipc,
        })
    })();

    let cfg = match parsed {
        Ok(c) => c,
        Err(msg) => {
            unsafe { write_err(err_buf, err_len, &msg) };
            return ptr::null_mut();
        }
    };

    match KdeHost::new(cfg) {
        Ok(host) => Box::into_raw(Box::new(CyclpaperKdeHost(host))),
        Err(msg) => {
            unsafe { write_err(err_buf, err_len, &msg) };
            ptr::null_mut()
        }
    }
}

/// Frees a host previously returned by [`cyclpaper_kde_host_new`]. `NULL` is a no-op.
///
/// # Safety
/// `host` must be `NULL` or a pointer returned by [`cyclpaper_kde_host_new`] not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyclpaper_kde_host_free(host: *mut CyclpaperKdeHost) {
    if !host.is_null() {
        drop(unsafe { Box::from_raw(host) });
    }
}

/// Loads or switches pack/scene/variant on an existing host.
///
/// # Safety
/// `host` must be a valid pointer; string pointers must be `NULL` or NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyclpaper_kde_host_apply(
    host: *mut CyclpaperKdeHost,
    path: *const c_char,
    variant: *const c_char,
    err_buf: *mut c_char,
    err_len: usize,
) -> bool {
    let Some(host) = (unsafe { host.as_mut() }) else {
        unsafe { write_err(err_buf, err_len, "null host handle") };
        return false;
    };
    let parsed = (|| -> Result<(Option<PathBuf>, Option<String>), String> {
        let p = unsafe { optional_cstr(path)? }.map(PathBuf::from);
        let v = unsafe { optional_cstr(variant)? };
        Ok((p, v))
    })();
    let (p, v) = match parsed {
        Ok(pair) => pair,
        Err(msg) => {
            unsafe { write_err(err_buf, err_len, &msg) };
            return false;
        }
    };
    match host.0.apply(p, v) {
        Ok(()) => true,
        Err(msg) => {
            unsafe { write_err(err_buf, err_len, &msg) };
            false
        }
    }
}

/// Updates occlusion state on the host.
///
/// # Safety
/// `host` must be `NULL` or a valid host pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyclpaper_kde_host_set_occluded(
    host: *mut CyclpaperKdeHost,
    occluded: bool,
) {
    if let Some(host) = unsafe { host.as_mut() } {
        host.0.set_occluded(occluded);
    }
}

/// Drains IPC requests and advances playback by `dt_secs`. Returns `false` if stopped.
///
/// # Safety
/// `host` must be `NULL` or a valid host pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyclpaper_kde_host_tick(
    host: *mut CyclpaperKdeHost,
    dt_secs: f64,
) -> bool {
    match unsafe { host.as_mut() } {
        Some(h) => h.0.tick(dt_secs),
        None => false,
    }
}

/// Renders the current RGBA8 frame into `out_frame`.
///
/// The pointer in `out_frame.rgba` stays valid until the next mutating call on `host`.
///
/// # Safety
/// `host` and `out_frame` must be valid pointers when non-`NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyclpaper_kde_host_render(
    host: *mut CyclpaperKdeHost,
    out_frame: *mut CyclpaperKdeFrame,
) -> bool {
    let (Some(host), Some(out)) = (unsafe { host.as_mut() }, unsafe { out_frame.as_mut() }) else {
        return false;
    };
    let Some((width, height, pixels)) = host.0.render() else {
        out.rgba = ptr::null();
        out.width = 0;
        out.height = 0;
        out.stride = 0;
        return false;
    };
    out.rgba = pixels.as_ptr().cast::<u8>();
    out.width = width;
    out.height = height;
    out.stride = width.saturating_mul(4);
    true
}

/// Returns `true` if the host is actively listening on its IPC Unix socket.
///
/// # Safety
/// `host` must be `NULL` or a valid host pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyclpaper_kde_host_ipc_active(host: *const CyclpaperKdeHost) -> bool {
    unsafe { host.as_ref() }.is_some_and(|h| h.0.ipc_active())
}

/// Returns the configured FPS cap (always >= 1), or `60` if `host` is `NULL`.
///
/// # Safety
/// `host` must be `NULL` or a valid host pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyclpaper_kde_host_fps_cap(host: *const CyclpaperKdeHost) -> u32 {
    unsafe { host.as_ref() }.map_or(60, |h| h.0.fps_cap())
}

/// Returns `true` if playback is currently paused (or occluded with `pause_on_fullscreen`).
///
/// # Safety
/// `host` must be `NULL` or a valid host pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn cyclpaper_kde_host_is_paused(host: *const CyclpaperKdeHost) -> bool {
    unsafe { host.as_ref() }.is_none_or(|h| h.0.is_paused())
}
