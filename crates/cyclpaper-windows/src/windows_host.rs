//! Windows desktop wallpaper host event loop (`Progman`/`WorkerW` + per-monitor DIB blitting).

#[cfg(not(windows))]
pub fn run(_cfg: cycl_ipc::DaemonConfig, _verbose: bool, _quiet: bool) -> anyhow::Result<()> {
    anyhow::bail!("cyclpaper-windows is only supported on Windows")
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod win32 {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result, bail};
    use cycl_core::render::blit_cover_argb32;
    use cycl_ipc::{DaemonConfig, DaemonEngine, IpcListener, WallpaperHost};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC,
        CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint, EnumDisplayMonitors,
        GetDC, GetMonitorInfoW, HBITMAP, HDC, HGDIOBJ, HMONITOR, InvalidateRect, MONITORINFO,
        PAINTSTRUCT, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
        ReleaseDC, SRCCOPY, ScreenToClient, SelectObject,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        EnumWindows, FindWindowExW, FindWindowW, GWL_STYLE, GWLP_USERDATA, GetClassNameW,
        GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, HWND_BOTTOM, HWND_TOP, IsIconic,
        IsWindowVisible, LWA_ALPHA, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW,
        PostMessageW, QS_ALLINPUT, RegisterClassW, RegisterWindowMessageW, SMTO_NORMAL,
        SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_SHOWWINDOW, SendMessageTimeoutW, SetLayeredWindowAttributes, SetParent,
        SetWindowLongPtrW, SetWindowPos, SystemParametersInfoW, TranslateMessage, UnregisterClassW,
        WM_APP, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_PAINT, WM_QUIT,
        WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
    };
    use windows_sys::core::BOOL;

    use crate::layout::{Rect, all_monitors_occluded, frame_wait_ms, monitor_occluded};

    const WM_APP_IPC_WAKE: u32 = WM_APP + 1;
    const WM_APP_STOP: u32 = WM_APP + 2;
    const OCCLUSION_POLL_INTERVAL: Duration = Duration::from_millis(250);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Thread-safe `HWND` handle wrapper used strictly with `PostMessageW`.
    #[derive(Clone, Copy)]
    struct SendHwnd(usize);

    impl SendHwnd {
        fn new(hwnd: HWND) -> Self {
            Self(hwnd as usize)
        }

        fn post(self, msg: u32) {
            if self.0 != 0 {
                // SAFETY: `PostMessageW` is explicitly thread-safe for posting messages to an HWND.
                unsafe {
                    PostMessageW(self.0 as HWND, msg, 0, 0);
                }
            }
        }
    }

    /// Shared flags updated by the hidden controller window procedure.
    struct ControllerState {
        taskbar_created_msg: u32,
        display_changed: AtomicBool,
        explorer_restarted: AtomicBool,
        stop_requested: AtomicBool,
    }

    /// GDI DIB-section backbuffer owned by a [`MonitorSurface`].
    ///
    /// A raw pointer to this heap-allocated struct is stored in `GWLP_USERDATA` of the monitor's
    /// wallpaper `HWND` so `WM_PAINT` can blit without flicker. [`MonitorSurface::drop`] clears
    /// `GWLP_USERDATA` and calls `DestroyWindow` *before* this struct is dropped.
    struct DibSurface {
        mem_dc: HDC,
        bitmap: HBITMAP,
        old_obj: HGDIOBJ,
        bits: *mut u8,
        byte_len: usize,
        width: u32,
        height: u32,
    }

    impl DibSurface {
        fn new(width: u32, height: u32) -> Result<Self> {
            let byte_len = (width as usize)
                .checked_mul(height as usize)
                .and_then(|px| px.checked_mul(4))
                .context("monitor dimensions overflow backbuffer size")?;

            // SAFETY: Creating a memory DC and top-down 32bpp BI_RGB DIB section with validated
            // non-zero dimensions; handles are released in `Drop`.
            unsafe {
                let screen_dc = GetDC(ptr::null_mut());
                let mem_dc = CreateCompatibleDC(screen_dc);
                ReleaseDC(ptr::null_mut(), screen_dc);
                if mem_dc.is_null() {
                    bail!("CreateCompatibleDC failed");
                }

                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: width as i32,
                        // Negative height requests a top-down DIB matching `blit_cover_argb32`.
                        biHeight: -(height as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB,
                        biSizeImage: 0,
                        biXPelsPerMeter: 0,
                        biYPelsPerMeter: 0,
                        biClrUsed: 0,
                        biClrImportant: 0,
                    },
                    bmiColors: [std::mem::zeroed(); 1],
                };

                let mut bits: *mut c_void = ptr::null_mut();
                let bitmap =
                    CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
                if bitmap.is_null() || bits.is_null() {
                    DeleteDC(mem_dc);
                    bail!("CreateDIBSection failed for {width}x{height}");
                }

                let old_obj = SelectObject(mem_dc, bitmap as HGDIOBJ);
                Ok(Self {
                    mem_dc,
                    bitmap,
                    old_obj,
                    bits: bits.cast::<u8>(),
                    byte_len,
                    width,
                    height,
                })
            }
        }

        fn pixels_mut(&mut self) -> &mut [u8] {
            // SAFETY: `bits` points to `byte_len` valid writable bytes owned by `bitmap`, which
            // remains alive until `Drop`.
            unsafe { std::slice::from_raw_parts_mut(self.bits, self.byte_len) }
        }

        fn blit_to(&self, dst_dc: HDC) {
            // SAFETY: `mem_dc` holds a valid `width x height` bitmap and `dst_dc` is a valid DC.
            unsafe {
                BitBlt(
                    dst_dc,
                    0,
                    0,
                    self.width as i32,
                    self.height as i32,
                    self.mem_dc,
                    0,
                    0,
                    SRCCOPY,
                );
            }
        }
    }

    impl Drop for DibSurface {
        fn drop(&mut self) {
            // SAFETY: Restore previous object before deleting bitmap and memory DC.
            unsafe {
                if !self.mem_dc.is_null() {
                    if !self.old_obj.is_null() {
                        SelectObject(self.mem_dc, self.old_obj);
                    }
                    DeleteDC(self.mem_dc);
                }
                if !self.bitmap.is_null() {
                    DeleteObject(self.bitmap as HGDIOBJ);
                }
            }
        }
    }

    /// Resolved Windows desktop parent for attaching wallpaper child windows.
    #[derive(Clone, Copy)]
    struct DesktopTarget {
        parent: HWND,
        insert_after: HWND,
        layered_child: bool,
        progman: HWND,
    }

    struct EnumDefViewCtx {
        defview_class: Vec<u16>,
        workerw_class: Vec<u16>,
        found_workerw: HWND,
    }

    unsafe extern "system" fn enum_windows_for_workerw(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to `EnumDefViewCtx` alive for the duration of `EnumWindows`.
        unsafe {
            let ctx = &mut *(lparam as *mut EnumDefViewCtx);
            let defview = FindWindowExW(
                hwnd,
                ptr::null_mut(),
                ctx.defview_class.as_ptr(),
                ptr::null(),
            );
            if !defview.is_null() {
                let workerw = FindWindowExW(
                    ptr::null_mut(),
                    hwnd,
                    ctx.workerw_class.as_ptr(),
                    ptr::null(),
                );
                if !workerw.is_null() {
                    ctx.found_workerw = workerw;
                    return 0; // Stop enumeration.
                }
            }
            1
        }
    }

    /// Locates the Windows desktop wallpaper layer, supporting both:
    /// - Classic Windows 10 / Windows 11 <= 23H2 (top-level `WorkerW` sibling behind `SHELLDLL_DefView`)
    /// - Windows 11 24H2+ `RaisedDesktop` (`WS_EX_LAYERED` child of `Progman` positioned below
    ///   `SHELLDLL_DefView` and above child `WorkerW`).
    fn find_desktop_target(verbose: bool) -> Result<DesktopTarget> {
        let progman_cls = wide("Progman");
        let defview_cls = wide("SHELLDLL_DefView");
        let workerw_cls = wide("WorkerW");

        // SAFETY: Standard Win32 window queries against desktop shell windows.
        unsafe {
            let progman = FindWindowW(progman_cls.as_ptr(), ptr::null());
            if progman.is_null() {
                bail!("failed to find Windows `Progman` desktop window");
            }

            // Ask Explorer to spawn/raise the desktop `WorkerW` layer.
            let mut result: usize = 0;
            SendMessageTimeoutW(progman, 0x052C, 0x0D, 0x01, SMTO_NORMAL, 1000, &mut result);

            // 1. Check classic top-level WorkerW sibling behind SHELLDLL_DefView.
            let mut ctx = EnumDefViewCtx {
                defview_class: defview_cls.clone(),
                workerw_class: workerw_cls.clone(),
                found_workerw: ptr::null_mut(),
            };
            EnumWindows(
                Some(enum_windows_for_workerw),
                (&mut ctx as *mut EnumDefViewCtx) as LPARAM,
            );
            if !ctx.found_workerw.is_null() {
                if verbose {
                    eprintln!("debug: attached to classic top-level WorkerW desktop host");
                }
                return Ok(DesktopTarget {
                    parent: ctx.found_workerw,
                    insert_after: HWND_TOP,
                    layered_child: false,
                    progman,
                });
            }

            // 2. Fallback trigger + check Windows 11 24H2+ child hierarchy inside Progman.
            SendMessageTimeoutW(progman, 0x052C, 0, 0, SMTO_NORMAL, 500, &mut result);
            let defview =
                FindWindowExW(progman, ptr::null_mut(), defview_cls.as_ptr(), ptr::null());
            let child_workerw =
                FindWindowExW(progman, ptr::null_mut(), workerw_cls.as_ptr(), ptr::null());

            if !defview.is_null() && !child_workerw.is_null() {
                if verbose {
                    eprintln!("debug: attached to Windows 11 24H2+ Progman layered desktop host");
                }
                return Ok(DesktopTarget {
                    parent: progman,
                    insert_after: defview,
                    layered_child: true,
                    progman,
                });
            }

            if !defview.is_null() {
                if verbose {
                    eprintln!("debug: attached directly under Progman behind SHELLDLL_DefView");
                }
                return Ok(DesktopTarget {
                    parent: progman,
                    insert_after: defview,
                    layered_child: false,
                    progman,
                });
            }

            if verbose {
                eprintln!("debug: falling back to Progman bottom Z-order");
            }
            Ok(DesktopTarget {
                parent: progman,
                insert_after: HWND_BOTTOM,
                layered_child: false,
                progman,
            })
        }
    }

    unsafe extern "system" fn enum_monitors_proc(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        // SAFETY: `lparam` points to `Vec<Rect>` alive during `EnumDisplayMonitors`.
        unsafe {
            let monitors = &mut *(lparam as *mut Vec<Rect>);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(hmonitor, &mut info) != 0 {
                let r = Rect::new(
                    info.rcMonitor.left,
                    info.rcMonitor.top,
                    info.rcMonitor.right,
                    info.rcMonitor.bottom,
                );
                if !r.is_empty() {
                    monitors.push(r);
                }
            }
            1
        }
    }

    fn enumerate_monitors() -> Vec<Rect> {
        let mut monitors = Vec::new();
        // SAFETY: Standard Win32 monitor enumeration.
        unsafe {
            EnumDisplayMonitors(
                ptr::null_mut(),
                ptr::null(),
                Some(enum_monitors_proc),
                (&mut monitors as *mut Vec<Rect>) as LPARAM,
            );
        }
        monitors
    }

    unsafe extern "system" fn wallpaper_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: `GWLP_USERDATA` is either null or points to a live `DibSurface` cleared before
        // `DestroyWindow`.
        unsafe {
            match msg {
                WM_ERASEBKGND => 1,
                WM_PAINT => {
                    let mut ps: PAINTSTRUCT = std::mem::zeroed();
                    let hdc = BeginPaint(hwnd, &mut ps);
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const DibSurface;
                    if !ptr.is_null() && !hdc.is_null() {
                        (*ptr).blit_to(hdc);
                    }
                    EndPaint(hwnd, &ps);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }

    unsafe extern "system" fn controller_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: `GWLP_USERDATA` is either null or points to a live `ControllerState` cleared
        // before `DestroyWindow`.
        unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ControllerState;
            if !ptr.is_null() {
                let state = &*ptr;
                if msg == WM_DISPLAYCHANGE {
                    state.display_changed.store(true, Ordering::Release);
                    return 0;
                }
                if state.taskbar_created_msg != 0 && msg == state.taskbar_created_msg {
                    state.explorer_restarted.store(true, Ordering::Release);
                    return 0;
                }
                if matches!(msg, WM_APP_STOP | WM_CLOSE | WM_DESTROY) {
                    state.stop_requested.store(true, Ordering::Release);
                    return 0;
                }
                if msg == WM_APP_IPC_WAKE {
                    return 0;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }

    /// One child wallpaper window + DIB backbuffer bound to a single physical monitor.
    struct MonitorSurface {
        screen_rect: Rect,
        hwnd: HWND,
        dib: Box<DibSurface>,
        dirty: bool,
    }

    impl MonitorSurface {
        fn new(
            screen_rect: Rect,
            target: DesktopTarget,
            class_name: &[u16],
            hinstance: *mut c_void,
        ) -> Result<Self> {
            let width = screen_rect.width();
            let height = screen_rect.height();
            let dib = Box::new(DibSurface::new(width, height)?);

            // Convert screen-space monitor origin into `target.parent` client coordinates so
            // multi-monitor setups with negative coordinates align accurately.
            let mut client_origin = POINT {
                x: screen_rect.left,
                y: screen_rect.top,
            };
            // SAFETY: Standard Win32 coordinate conversion and child window creation/parenting.
            let hwnd = unsafe {
                ScreenToClient(target.parent, &mut client_origin);

                let mut ex_style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT;
                if target.layered_child {
                    ex_style |= WS_EX_LAYERED;
                }

                let title = wide("cyclpaper");
                let hwnd = CreateWindowExW(
                    ex_style,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                    screen_rect.left,
                    screen_rect.top,
                    width as i32,
                    height as i32,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    hinstance,
                    ptr::null(),
                );
                if hwnd.is_null() {
                    bail!("CreateWindowExW failed for monitor {width}x{height}");
                }

                if target.layered_child {
                    SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
                }

                SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&*dib as *const DibSurface) as isize);

                SetParent(hwnd, target.parent);
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                SetWindowLongPtrW(
                    hwnd,
                    GWL_STYLE,
                    (style & !(WS_POPUP as isize)) | (WS_CHILD as isize) | (WS_VISIBLE as isize),
                );
                SetWindowPos(
                    hwnd,
                    target.insert_after,
                    client_origin.x,
                    client_origin.y,
                    width as i32,
                    height as i32,
                    SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
                );
                hwnd
            };

            Ok(Self {
                screen_rect,
                hwnd,
                dib,
                dirty: true,
            })
        }

        fn draw(&mut self, src: &[u32], src_w: u32, src_h: u32) {
            let dst_w = self.dib.width;
            let dst_h = self.dib.height;
            blit_cover_argb32(src, src_w, src_h, self.dib.pixels_mut(), dst_w, dst_h);

            // SAFETY: Presenting backbuffer directly to our window DC and releasing it immediately.
            unsafe {
                let hdc = GetDC(self.hwnd);
                if !hdc.is_null() {
                    self.dib.blit_to(hdc);
                    ReleaseDC(self.hwnd, hdc);
                }
            }
            self.dirty = false;
        }
    }

    impl Drop for MonitorSurface {
        fn drop(&mut self) {
            // SAFETY: Clear `GWLP_USERDATA` before destroying the window so `WM_PAINT` can never
            // observe a dangling `DibSurface` pointer while `self.dib` drops afterward.
            unsafe {
                if !self.hwnd.is_null() {
                    SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                    DestroyWindow(self.hwnd);
                }
            }
        }
    }

    fn window_class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        // SAFETY: `buf` is a valid writable UTF-16 buffer.
        let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
    }

    /// Queries the active foreground window rectangle for fullscreen occlusion checks, ignoring
    /// desktop shell, taskbar, minimized, invisible, and our own windows.
    fn foreground_occluder_rect(
        ctrl_hwnd: HWND,
        target: DesktopTarget,
        monitors: &[MonitorSurface],
    ) -> Option<Rect> {
        // SAFETY: Read-only Win32 window state queries.
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null()
                || fg == ctrl_hwnd
                || fg == target.parent
                || fg == target.progman
                || monitors.iter().any(|m| m.hwnd == fg)
            {
                return None;
            }
            if IsWindowVisible(fg) == 0 || IsIconic(fg) != 0 {
                return None;
            }
            let cls = window_class_name(fg);
            if matches!(
                cls.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return None;
            }
            let mut r: RECT = std::mem::zeroed();
            if GetWindowRect(fg, &mut r) == 0 {
                return None;
            }
            let rect = Rect::new(r.left, r.top, r.right, r.bottom);
            (!rect.is_empty()).then_some(rect)
        }
    }

    /// Restores the static desktop background repaint after removing our wallpaper child windows.
    fn refresh_desktop(target: DesktopTarget) {
        // SAFETY: Standard Win32 repaint and non-persistent `SPI_SETDESKWALLPAPER` refresh.
        unsafe {
            let flags = RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW;
            InvalidateRect(target.parent, ptr::null(), 1);
            RedrawWindow(target.parent, ptr::null(), ptr::null_mut(), flags);
            if target.parent != target.progman {
                InvalidateRect(target.progman, ptr::null(), 1);
                RedrawWindow(target.progman, ptr::null(), ptr::null_mut(), flags);
            }

            // Re-trigger wallpaper redraw only if a wallpaper file path is configured (without
            // `SPIF_UPDATEINIFILE`, so user settings/registry are never modified).
            let mut path_buf = [0u16; 1024];
            if SystemParametersInfoW(
                SPI_GETDESKWALLPAPER,
                path_buf.len() as u32,
                path_buf.as_mut_ptr().cast(),
                0,
            ) != 0
                && path_buf[0] != 0
            {
                SystemParametersInfoW(
                    SPI_SETDESKWALLPAPER,
                    0,
                    path_buf.as_mut_ptr().cast(),
                    SPIF_SENDCHANGE,
                );
            }
        }
    }

    struct RegisteredClasses {
        hinstance: *mut c_void,
        ctrl_class: Vec<u16>,
        wallpaper_class: Vec<u16>,
    }

    impl RegisteredClasses {
        fn register() -> Result<Self> {
            let pid = std::process::id();
            let ctrl_class = wide(&format!("CyclpaperControllerWindow_{pid}"));
            let wallpaper_class = wide(&format!("CyclpaperWallpaperWindow_{pid}"));
            // SAFETY: Registering two process-scoped Win32 window classes with valid WndProcs.
            unsafe {
                let hinstance = GetModuleHandleW(ptr::null());
                let ctrl_wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(controller_wndproc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: ptr::null_mut(),
                    hCursor: ptr::null_mut(),
                    hbrBackground: ptr::null_mut(),
                    lpszMenuName: ptr::null(),
                    lpszClassName: ctrl_class.as_ptr(),
                };
                if RegisterClassW(&ctrl_wc) == 0 {
                    bail!("RegisterClassW failed for controller window");
                }

                let wp_wc = WNDCLASSW {
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(wallpaper_wndproc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: ptr::null_mut(),
                    hCursor: ptr::null_mut(),
                    hbrBackground: ptr::null_mut(),
                    lpszMenuName: ptr::null(),
                    lpszClassName: wallpaper_class.as_ptr(),
                };
                if RegisterClassW(&wp_wc) == 0 {
                    UnregisterClassW(ctrl_class.as_ptr(), hinstance);
                    bail!("RegisterClassW failed for wallpaper window");
                }

                Ok(Self {
                    hinstance,
                    ctrl_class,
                    wallpaper_class,
                })
            }
        }
    }

    impl Drop for RegisteredClasses {
        fn drop(&mut self) {
            // SAFETY: Unregistering classes after all windows using them have been destroyed.
            unsafe {
                UnregisterClassW(self.wallpaper_class.as_ptr(), self.hinstance);
                UnregisterClassW(self.ctrl_class.as_ptr(), self.hinstance);
            }
        }
    }

    struct ControllerWindow {
        hwnd: HWND,
        state: Box<ControllerState>,
    }

    impl ControllerWindow {
        fn new(classes: &RegisteredClasses) -> Result<Self> {
            // SAFETY: `RegisterWindowMessageW` and `CreateWindowExW` for a hidden top-level
            // message window that receives broadcast `WM_DISPLAYCHANGE` and `TaskbarCreated`.
            let taskbar_created_msg =
                unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
            let state = Box::new(ControllerState {
                taskbar_created_msg,
                display_changed: AtomicBool::new(false),
                explorer_restarted: AtomicBool::new(false),
                stop_requested: AtomicBool::new(false),
            });

            let hwnd = unsafe {
                let hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    classes.ctrl_class.as_ptr(),
                    wide("cyclpaper-controller").as_ptr(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    classes.hinstance,
                    ptr::null(),
                );
                if hwnd.is_null() {
                    bail!("CreateWindowExW failed for hidden controller window");
                }
                SetWindowLongPtrW(
                    hwnd,
                    GWLP_USERDATA,
                    (&*state as *const ControllerState) as isize,
                );
                hwnd
            };

            Ok(Self { hwnd, state })
        }

        fn send_handle(&self) -> SendHwnd {
            SendHwnd::new(self.hwnd)
        }
    }

    impl Drop for ControllerWindow {
        fn drop(&mut self) {
            // SAFETY: Clear `GWLP_USERDATA` before destroying the controller window.
            unsafe {
                if !self.hwnd.is_null() {
                    SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                    DestroyWindow(self.hwnd);
                }
            }
        }
    }

    fn build_monitor_surfaces(
        target: DesktopTarget,
        classes: &RegisteredClasses,
        verbose: bool,
    ) -> Vec<MonitorSurface> {
        let mut surfaces = Vec::new();
        for rect in enumerate_monitors() {
            match MonitorSurface::new(rect, target, &classes.wallpaper_class, classes.hinstance) {
                Ok(surface) => {
                    if verbose {
                        eprintln!(
                            "debug: attached wallpaper window {}x{} at ({}, {})",
                            rect.width(),
                            rect.height(),
                            rect.left,
                            rect.top
                        );
                    }
                    surfaces.push(surface);
                }
                Err(e) => {
                    eprintln!("warning: failed to attach wallpaper monitor surface: {e:#}");
                }
            }
        }
        surfaces
    }

    pub fn run(cfg: DaemonConfig, verbose: bool, quiet: bool) -> Result<()> {
        // Enable Per-Monitor DPI Awareness V2 so monitor coordinates are true physical pixels.
        // SAFETY: Process-wide DPI awareness configuration before creating any windows.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }

        let socket_path = cfg.socket_path.clone();
        let pause_on_fullscreen = cfg.pause_on_fullscreen;
        let mut engine = DaemonEngine::new(cfg).context("failed to initialize daemon engine")?;

        let classes = RegisteredClasses::register()?;
        let ctrl = ControllerWindow::new(&classes)?;
        let ctrl_send = ctrl.send_handle();

        let ipc = IpcListener::bind(&socket_path, move || {
            ctrl_send.post(WM_APP_IPC_WAKE);
        })
        .with_context(|| format!("failed to bind IPC socket {}", socket_path.display()))?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_flag_sig = Arc::clone(&stop_flag);
        let sig_hwnd = ctrl.send_handle();
        let _ = ctrlc::set_handler(move || {
            stop_flag_sig.store(true, Ordering::Release);
            sig_hwnd.post(WM_APP_STOP);
        });

        let mut target = find_desktop_target(verbose)?;
        let mut surfaces = build_monitor_surfaces(target, &classes, verbose);

        if !quiet {
            eprintln!(
                "cyclpaper-windows listening on {}",
                ipc.socket_path().display()
            );
        }

        let mut last_tick = Instant::now();
        let mut last_occlusion_check = Instant::now() - OCCLUSION_POLL_INTERVAL;
        let mut cached_fg_rect: Option<Rect> = None;

        'main: loop {
            // Drain all pending Win32 messages without blocking.
            // SAFETY: Standard Win32 message pump.
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_QUIT {
                        break 'main;
                    }
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            // Re-attach if Explorer restarted or display topology changed.
            if ctrl.state.explorer_restarted.swap(false, Ordering::AcqRel) {
                if verbose {
                    eprintln!("debug: explorer restarted; re-attaching desktop wallpaper");
                }
                surfaces.clear();
                if let Ok(new_target) = find_desktop_target(verbose) {
                    target = new_target;
                    surfaces = build_monitor_surfaces(target, &classes, verbose);
                }
            } else if ctrl.state.display_changed.swap(false, Ordering::AcqRel) {
                if verbose {
                    eprintln!("debug: display configuration changed; rebuilding monitor surfaces");
                }
                surfaces.clear();
                surfaces = build_monitor_surfaces(target, &classes, verbose);
            }

            let handled = ipc.drain(&mut engine);
            if handled > 0 {
                if verbose {
                    eprintln!("debug: handled {handled} IPC request(s)");
                }
                for s in &mut surfaces {
                    s.dirty = true;
                }
            }

            if stop_flag.load(Ordering::Acquire)
                || ctrl.state.stop_requested.load(Ordering::Acquire)
                || engine.should_stop()
            {
                break;
            }

            // Throttled fullscreen occlusion check for `--pause-on-fullscreen`.
            let now = Instant::now();
            if pause_on_fullscreen
                && now.duration_since(last_occlusion_check) >= OCCLUSION_POLL_INTERVAL
            {
                last_occlusion_check = now;
                cached_fg_rect = foreground_occluder_rect(ctrl.hwnd, target, &surfaces);
                let mon_rects: Vec<Rect> = surfaces.iter().map(|s| s.screen_rect).collect();
                engine.set_occluded(all_monitors_occluded(&mon_rects, cached_fg_rect));
            } else if !pause_on_fullscreen {
                cached_fg_rect = None;
                engine.set_occluded(false);
            }

            let dt = now.duration_since(last_tick).as_secs_f64();
            last_tick = now;
            engine.advance(dt);

            let any_dirty = surfaces.iter().any(|s| s.dirty);
            let active_tick = !engine.is_paused() && engine.has_scene();
            if (active_tick || any_dirty)
                && let Some((src_w, src_h, frame)) = engine.render()
            {
                let frame_copy: Vec<u32> = frame.to_vec();
                for surface in &mut surfaces {
                    if pause_on_fullscreen
                        && !surface.dirty
                        && monitor_occluded(surface.screen_rect, cached_fg_rect)
                    {
                        continue;
                    }
                    surface.draw(&frame_copy, src_w, src_h);
                }
            }

            let wait_ms = frame_wait_ms(engine.fps_cap(), engine.is_paused(), engine.has_scene());
            // SAFETY: Waiting on message queue input up to `wait_ms` milliseconds.
            unsafe {
                MsgWaitForMultipleObjects(0, ptr::null(), 0, wait_ms, QS_ALLINPUT);
            }
        }

        // Tear down wallpaper child windows before refreshing the static desktop background.
        drop(surfaces);
        refresh_desktop(target);
        drop(ctrl);
        drop(classes);
        drop(ipc);

        Ok(())
    }
}

#[cfg(windows)]
pub use win32::run;
