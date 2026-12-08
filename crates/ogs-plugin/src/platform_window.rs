//! Standalone-only native window helpers for initial maximized sizing and live
//! OS window resizing.
//!
//! Only activated when [`set_standalone_mode`] is called by `ogs-app`. CLAP and
//! VST3 plugins running inside a host DAW never touch the host's window.

use std::sync::atomic::{AtomicBool, Ordering};

static STANDALONE_MODE: AtomicBool = AtomicBool::new(false);

/// Marks the current process as the standalone desktop application.
pub fn set_standalone_mode(enabled: bool) {
    STANDALONE_MODE.store(enabled, Ordering::Relaxed);
}

/// Returns whether the process is running as the standalone desktop app.
pub fn is_standalone_mode() -> bool {
    STANDALONE_MODE.load(Ordering::Relaxed)
}

/// Computes a scale factor that fits a `(logical_w, logical_h)` UI inside a
/// `(screen_w, screen_h)` display while leaving room for OS bars and chrome.
pub fn fit_scale_for_screen(
    screen_w: f64,
    screen_h: f64,
    logical_w: u32,
    logical_h: u32,
    min_scale: f64,
    max_scale: f64,
) -> Option<f64> {
    if !screen_w.is_finite()
        || !screen_h.is_finite()
        || screen_w <= 0.0
        || screen_h <= 0.0
        || logical_w == 0
        || logical_h == 0
    {
        return None;
    }
    // Leave margin for the OS menu bar, taskbar/dock, and window title bar.
    let avail_w = (screen_w - 20.0).max(400.0);
    let avail_h = (screen_h - 108.0).max(300.0);
    let scale = (avail_w / logical_w as f64).min(avail_h / logical_h as f64);
    if scale.is_finite() {
        Some(scale.clamp(min_scale, max_scale))
    } else {
        None
    }
}

/// Computes the initial maximized scale factor for the primary display, if the
/// OS reports it. Returns `None` outside standalone mode or on unsupported OSes.
pub fn standalone_initial_scale(
    logical_w: u32,
    logical_h: u32,
    min_scale: f64,
    max_scale: f64,
) -> Option<f64> {
    if !is_standalone_mode() {
        return None;
    }
    let (sw, sh) = primary_screen_size()?;
    fit_scale_for_screen(sw, sh, logical_w, logical_h, min_scale, max_scale)
}

/// Computes a fit-to-screen scale factor for the user "Max" button.
pub fn current_fit_scale(
    logical_w: u32,
    logical_h: u32,
    min_scale: f64,
    max_scale: f64,
) -> Option<f64> {
    let (sw, sh) = primary_screen_size()?;
    fit_scale_for_screen(sw, sh, logical_w, logical_h, min_scale, max_scale)
}

/// Configures the standalone OS window so it can be resized by dragging its
/// native borders/corners or clicking its maximize/zoom button.
///
/// Returns `true` once the window has been configured. Must be called from the
/// GUI main thread.
pub fn configure_standalone_window(logical_w: u32, logical_h: u32, min_scale: f64) -> bool {
    if !is_standalone_mode() {
        return true;
    }
    platform::configure_standalone_window(logical_w, logical_h, min_scale)
}

/// Polls the standalone OS window's current content size and returns the
/// corresponding uniform UI scale factor whenever the user is not mid-drag.
///
/// Must be called from the GUI main thread.
pub fn poll_standalone_window_scale(
    logical_w: u32,
    logical_h: u32,
    min_scale: f64,
    max_scale: f64,
) -> Option<f64> {
    if !is_standalone_mode() || logical_w == 0 || logical_h == 0 {
        return None;
    }
    let (w, h) = platform::standalone_content_size()?;
    if !w.is_finite() || !h.is_finite() || w < 100.0 || h < 100.0 {
        return None;
    }
    let scale = (w / logical_w as f64).min(h / logical_h as f64);
    if scale.is_finite() {
        Some(scale.clamp(min_scale, max_scale))
    } else {
        None
    }
}

fn primary_screen_size() -> Option<(f64, f64)> {
    platform::primary_screen_size()
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::{c_char, c_void, CStr};

    type Id = *mut c_void;
    type Sel = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    const NS_WINDOW_STYLE_MASK_RESIZABLE: usize = 1 << 3;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
    }

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn objc_msgSend();
        #[cfg(target_arch = "x86_64")]
        fn objc_msgSend_stret();
    }

    unsafe fn sel(name: &CStr) -> Sel {
        sel_registerName(name.as_ptr())
    }

    unsafe fn msg_id(obj: Id, s: Sel) -> Id {
        let f: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const c_void);
        f(obj, s)
    }

    unsafe fn msg_usize(obj: Id, s: Sel) -> usize {
        let f: extern "C" fn(Id, Sel) -> usize = std::mem::transmute(objc_msgSend as *const c_void);
        f(obj, s)
    }

    unsafe fn msg_bool(obj: Id, s: Sel) -> bool {
        let f: extern "C" fn(Id, Sel) -> i8 = std::mem::transmute(objc_msgSend as *const c_void);
        f(obj, s) != 0
    }

    unsafe fn msg_bool_id(obj: Id, s: Sel, arg: Id) -> bool {
        let f: extern "C" fn(Id, Sel, Id) -> i8 =
            std::mem::transmute(objc_msgSend as *const c_void);
        f(obj, s, arg) != 0
    }

    unsafe fn msg_id_usize(obj: Id, s: Sel, arg: usize) -> Id {
        let f: extern "C" fn(Id, Sel, usize) -> Id =
            std::mem::transmute(objc_msgSend as *const c_void);
        f(obj, s, arg)
    }

    unsafe fn msg_void_usize(obj: Id, s: Sel, arg: usize) {
        let f: extern "C" fn(Id, Sel, usize) = std::mem::transmute(objc_msgSend as *const c_void);
        f(obj, s, arg);
    }

    unsafe fn msg_void_size(obj: Id, s: Sel, arg: CGSize) {
        let f: extern "C" fn(Id, Sel, CGSize) = std::mem::transmute(objc_msgSend as *const c_void);
        f(obj, s, arg);
    }

    unsafe fn msg_void(obj: Id, s: Sel) {
        let f: extern "C" fn(Id, Sel) = std::mem::transmute(objc_msgSend as *const c_void);
        f(obj, s);
    }

    #[cfg(target_arch = "aarch64")]
    unsafe fn msg_rect(obj: Id, s: Sel) -> CGRect {
        let f: extern "C" fn(Id, Sel) -> CGRect =
            std::mem::transmute(objc_msgSend as *const c_void);
        f(obj, s)
    }

    #[cfg(target_arch = "x86_64")]
    unsafe fn msg_rect(obj: Id, s: Sel) -> CGRect {
        let f: extern "C" fn(*mut CGRect, Id, Sel) =
            std::mem::transmute(objc_msgSend_stret as *const c_void);
        let mut rect = CGRect::default();
        f(&mut rect, obj, s);
        rect
    }

    unsafe fn is_editor_window(win: Id, panel_cls: Id) -> bool {
        if win.is_null() {
            return false;
        }
        if !panel_cls.is_null() && msg_bool_id(win, sel(c"isKindOfClass:"), panel_cls) {
            return false;
        }
        msg_bool(win, sel(c"isVisible")) && msg_bool(win, sel(c"canBecomeMainWindow"))
    }

    unsafe fn standalone_ns_window() -> Option<Id> {
        let cls = objc_getClass(c"NSApplication".as_ptr());
        if cls.is_null() {
            return None;
        }
        let app = msg_id(cls, sel(c"sharedApplication"));
        if app.is_null() {
            return None;
        }
        let panel_cls = objc_getClass(c"NSPanel".as_ptr());
        let main = msg_id(app, sel(c"mainWindow"));
        if is_editor_window(main, panel_cls) {
            return Some(main);
        }
        let windows = msg_id(app, sel(c"windows"));
        if windows.is_null() {
            return None;
        }
        let count = msg_usize(windows, sel(c"count"));
        for i in 0..count {
            let win = msg_id_usize(windows, sel(c"objectAtIndex:"), i);
            if is_editor_window(win, panel_cls) {
                return Some(win);
            }
        }
        None
    }

    pub fn primary_screen_size() -> Option<(f64, f64)> {
        let bounds = unsafe { CGDisplayBounds(CGMainDisplayID()) };
        if bounds.size.width > 0.0 && bounds.size.height > 0.0 {
            Some((bounds.size.width, bounds.size.height))
        } else {
            None
        }
    }

    pub fn configure_standalone_window(logical_w: u32, logical_h: u32, min_scale: f64) -> bool {
        unsafe {
            let Some(win) = standalone_ns_window() else {
                return false;
            };
            let mask = msg_usize(win, sel(c"styleMask"));
            msg_void_usize(
                win,
                sel(c"setStyleMask:"),
                mask | NS_WINDOW_STYLE_MASK_RESIZABLE,
            );
            msg_void_size(
                win,
                sel(c"setContentAspectRatio:"),
                CGSize {
                    width: logical_w as f64,
                    height: logical_h as f64,
                },
            );
            msg_void_size(
                win,
                sel(c"setContentMinSize:"),
                CGSize {
                    width: (logical_w as f64 * min_scale).round(),
                    height: (logical_h as f64 * min_scale).round(),
                },
            );
            msg_void(win, sel(c"center"));
            true
        }
    }

    pub fn standalone_content_size() -> Option<(f64, f64)> {
        unsafe {
            let win = standalone_ns_window()?;
            if msg_bool(win, sel(c"inLiveResize")) {
                return None;
            }
            let view = msg_id(win, sel(c"contentView"));
            if view.is_null() {
                return None;
            }
            let bounds = msg_rect(view, sel(c"bounds"));
            Some((bounds.size.width, bounds.size.height))
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub fn primary_screen_size() -> Option<(f64, f64)> {
        None
    }

    pub fn configure_standalone_window(_logical_w: u32, _logical_h: u32, _min_scale: f64) -> bool {
        true
    }

    pub fn standalone_content_size() -> Option<(f64, f64)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_scale_fits_laptop_and_4k_displays() {
        let laptop = fit_scale_for_screen(1440.0, 900.0, 1360, 840, 0.55, 2.50).unwrap();
        assert!((0.85..=1.0).contains(&laptop), "laptop scale {laptop}");

        let large = fit_scale_for_screen(2560.0, 1440.0, 1360, 840, 0.55, 2.50).unwrap();
        assert!((1.5..=1.7).contains(&large), "2560x1440 scale {large}");

        assert!(fit_scale_for_screen(0.0, 900.0, 1360, 840, 0.55, 2.50).is_none());
        assert!(fit_scale_for_screen(f64::NAN, 900.0, 1360, 840, 0.55, 2.50).is_none());
    }
}
