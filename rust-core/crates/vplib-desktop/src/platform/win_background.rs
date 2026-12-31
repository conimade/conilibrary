//! Native Win32 background brush for the ConiLibrary window class.
//!
//! Injecting a dark warm-wood class background brush before the first paint
//! prevents the default white Win32 client area from flashing while the wgpu
//! surface is being created.

use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

/// `COLORREF` for the warm-wood background (`RGB(36, 22, 13)` encoded as
/// `0x00BBGGRR`): `0x00_0D_16_24`.
pub const WARM_WOOD_COLORREF: u32 = 0x000D_1624;

/// Applies the dark warm-wood background brush to the window class so Win32
/// erases the client area in the theme colour instead of white.
#[cfg(target_os = "windows")]
pub fn apply_dark_background(window: &Window) -> bool {
    use std::ffi::c_void;

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateSolidBrush(color: u32) -> *mut c_void;
    }
    #[link(name = "user32")]
    extern "system" {
        fn SetClassLongPtrW(hwnd: *mut c_void, index: i32, new_long: isize) -> isize;
        fn InvalidateRect(hwnd: *mut c_void, rect: *const c_void, erase: i32) -> i32;
        fn UpdateWindow(hwnd: *mut c_void) -> i32;
    }

    const GCLP_HBRBACKGROUND: i32 = -10;
    let Ok(handle) = window.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return false;
    };
    let hwnd = win32.hwnd.get() as *mut c_void;
    if hwnd.is_null() {
        return false;
    }
    let brush = unsafe { CreateSolidBrush(WARM_WOOD_COLORREF) };
    if brush.is_null() {
        return false;
    }
    // The class brush is owned by the window class once installed; do not
    // delete it while the window is alive.
    let previous = unsafe { SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, brush as isize) };
    if previous == 0 {
        // Still invalidate so the client area is erased with the brush even if
        // the class lookup failed for a child window.
        unsafe {
            InvalidateRect(hwnd, std::ptr::null(), 1);
            UpdateWindow(hwnd);
        }
        return false;
    }
    unsafe {
        InvalidateRect(hwnd, std::ptr::null(), 1);
        UpdateWindow(hwnd);
    }
    true
}

#[cfg(not(target_os = "windows"))]
pub fn apply_dark_background(_window: &Window) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_wood_brush_is_dark_and_not_white() {
        let r = WARM_WOOD_COLORREF & 0xFF;
        let g = (WARM_WOOD_COLORREF >> 8) & 0xFF;
        let b = (WARM_WOOD_COLORREF >> 16) & 0xFF;
        assert!(r < 80 && g < 80 && b < 80, "brush must be dark: {r},{g},{b}");
        assert_ne!(WARM_WOOD_COLORREF, 0x00FF_FFFF);
    }
}
