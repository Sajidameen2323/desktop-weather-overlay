//! Finds the ledges weather can settle on: the top edge of every visible top-level
//! window, in z-order (front first) so overlapped stretches can be clipped away, plus
//! the bottom edge of each monitor for the ground.

use std::ffi::c_void;
use std::mem::zeroed;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetLayeredWindowAttributes, GetWindowLongW, GetWindowRect,
    IsIconic, IsWindowVisible, GWL_EXSTYLE, LWA_ALPHA, WS_EX_LAYERED, WS_EX_TRANSPARENT,
};

/// A window's frame in overlay-relative pixels.
#[derive(Clone, Copy)]
pub struct WinRect {
    pub hwnd: isize,
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

/// Window classes that are never a surface: the desktop itself, shadows, IME and
/// tooltip helpers. They are either full-screen backdrops or transient scraps.
const SKIP_CLASSES: [&str; 7] = [
    "Progman",
    "WorkerW",
    "SysShadow",
    "tooltips_class32",
    "MSCTFIME UI",
    "Default IME",
    "Shell_InputSwitchTopLevelWindow",
];

struct ScanCtx {
    out: Vec<WinRect>,
    exclude: [isize; 2],
    origin: (i32, i32),
    size: (i32, i32),
}

/// Visible top-level windows, front-most first. `origin`/`size` describe the overlay.
pub unsafe fn scan(exclude: [isize; 2], origin: (i32, i32), size: (i32, i32)) -> Vec<WinRect> {
    let mut ctx = ScanCtx {
        out: Vec::with_capacity(32),
        exclude,
        origin,
        size,
    };
    EnumWindows(Some(enum_proc), &mut ctx as *mut ScanCtx as LPARAM);
    ctx.out
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam as *mut ScanCtx);
    if ctx.out.len() >= 48 {
        return 0; // deep enough; anything further is covered anyway
    }
    if let Some(r) = usable_rect(hwnd, ctx) {
        ctx.out.push(r);
    }
    1
}

unsafe fn usable_rect(hwnd: HWND, ctx: &ScanCtx) -> Option<WinRect> {
    let handle = hwnd as isize;
    if ctx.exclude.contains(&handle) {
        return None;
    }
    if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return None;
    }

    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    // Click-through windows are somebody else's overlay (ours included): you can see
    // through them, so snow must not land on them or be blocked by them.
    if ex & WS_EX_TRANSPARENT != 0 {
        return None;
    }
    // Layered windows faded to nearly nothing are not really on screen either.
    if ex & WS_EX_LAYERED != 0 {
        let mut key = 0u32;
        let mut alpha = 0u8;
        let mut flags = 0u32;
        if GetLayeredWindowAttributes(hwnd, &mut key, &mut alpha, &mut flags) != 0
            && flags & LWA_ALPHA != 0
            && alpha < 24
        {
            return None;
        }
    }

    // UWP apps keep hidden windows around that are "visible" but cloaked by DWM.
    let mut cloaked: u32 = 0;
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED as u32,
        &mut cloaked as *mut u32 as *mut c_void,
        std::mem::size_of::<u32>() as u32,
    ) == 0
        && cloaked != 0
    {
        return None;
    }

    let mut class = [0u16; 64];
    let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
    let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
    if SKIP_CLASSES.contains(&class.as_str()) {
        return None;
    }

    // Extended frame bounds excludes the invisible resize border, so snow lands on
    // the line you actually see.
    let mut r: RECT = zeroed();
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS as u32,
        &mut r as *mut RECT as *mut c_void,
        std::mem::size_of::<RECT>() as u32,
    ) != 0
        && GetWindowRect(hwnd, &mut r) == 0
    {
        return None;
    }

    let (ox, oy) = ctx.origin;
    let (vw, vh) = ctx.size;
    let rect = WinRect {
        hwnd: handle,
        x0: r.left - ox,
        y0: r.top - oy,
        x1: r.right - ox,
        y1: r.bottom - oy,
    };

    if rect.x1 - rect.x0 < 40 || rect.y1 - rect.y0 < 24 {
        return None;
    }
    if rect.x1 <= 0 || rect.y1 <= 0 || rect.x0 >= vw || rect.y0 >= vh {
        return None;
    }
    // A window covering the whole desktop is a wallpaper host, not a ledge.
    if rect.x0 <= 0 && rect.y0 <= 0 && rect.x1 >= vw && rect.y1 >= vh {
        return None;
    }
    Some(rect)
}

/// Monitor rectangles in overlay-relative pixels. Each one gets its own ground line,
/// so on a multi-monitor desktop snow settles at the bottom of every screen rather
/// than only at the bottom of the bounding box.
pub unsafe fn monitors(origin: (i32, i32)) -> Vec<(i32, i32, i32, i32)> {
    let mut out: Vec<(i32, i32, i32, i32)> = Vec::with_capacity(2);
    EnumDisplayMonitors(
        null_mut(),
        std::ptr::null(),
        Some(monitor_proc),
        &mut out as *mut Vec<(i32, i32, i32, i32)> as LPARAM,
    );
    let (ox, oy) = origin;
    for m in out.iter_mut() {
        m.0 -= ox;
        m.1 -= oy;
        m.2 -= ox;
        m.3 -= oy;
    }
    out
}

unsafe extern "system" fn monitor_proc(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let out = &mut *(lparam as *mut Vec<(i32, i32, i32, i32)>);
    let mut info: MONITORINFO = zeroed();
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(monitor, &mut info) != 0 {
        let r = info.rcMonitor;
        out.push((r.left, r.top, r.right, r.bottom));
    }
    1
}

/// Remove `cut` from a set of x-spans (used to clip covered stretches of a ledge).
pub fn subtract(spans: &[(i32, i32)], cut: (i32, i32)) -> Vec<(i32, i32)> {
    let mut out = Vec::with_capacity(spans.len() + 1);
    for &(a, b) in spans {
        if cut.1 <= a || cut.0 >= b {
            out.push((a, b));
            continue;
        }
        if cut.0 > a {
            out.push((a, cut.0));
        }
        if cut.1 < b {
            out.push((cut.1, b));
        }
    }
    out
}
