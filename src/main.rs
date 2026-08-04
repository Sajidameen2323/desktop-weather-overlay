#![windows_subsystem = "windows"]

//! Desktop Weather - rain, snow or a volcanic eruption over your Windows desktop.
//!
//! Two windows: a custom-painted control panel (see `ui`), and a click-through
//! layered overlay spanning the whole virtual desktop that the simulation (`scene`)
//! repaints every frame through a premultiplied DIB (`canvas`).

mod canvas;
mod scene;
mod surfaces;
mod ui;

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromWindow, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRect, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClassNameW, GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowPlacement,
    GetWindowRect, KillTimer, LoadCursorW, LoadIconW, PostQuitMessage,
    RegisterClassExW, SendMessageW, SetTimer, SetWindowPos, ShowWindow, TranslateMessage,
    ICON_BIG, ICON_SMALL, IDC_ARROW, MSG, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOMOVE, SWP_NOZORDER, SW_HIDE, SW_SHOWMAXIMIZED,
    SW_SHOWNOACTIVATE, WINDOWPLACEMENT,
    WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_SETICON, WM_TIMER, WNDCLASSEXW, WS_CAPTION,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_VISIBLE,
};

use canvas::Canvas;
use scene::{Mode, Scene, MAX_LEVEL, MIN_LEVEL};
use ui::{Fonts, Hit, Layout, Painter, View};

const ID_TIMER: usize = 1;
/// ~60 fps; the timer's real granularity is about 15.6 ms.
const FRAME_FAST_MS: u32 = 16;
/// Fallback pace when a frame costs too much - still smooth, half the work.
const FRAME_SLOW_MS: u32 = 33;
/// Idle poll while paused behind a fullscreen app.
const FRAME_PAUSED_MS: u32 = 500;
/// Per-frame budget. Above this the simulation drops to the slow pace; well below it,
/// it climbs back. Keeps the app off the critical path of whatever you're doing.
const BUDGET_MS: f32 = 7.0;
const ICON_ID: u32 = 1;

struct App {
    main: HWND,
    overlay: HWND,
    mode: Mode,
    level: i32,
    scene: Option<Scene>,
    canvas: Option<Canvas>,
    origin: (i32, i32),
    last_tick: u64,
    frame: u64,
    /// Smoothed cost of one frame's work, in milliseconds.
    work_ms: f32,
    frame_ms: u32,
    paused: bool,
    status: String,
    hover: Hit,
    pressed: Hit,
    layout: Layout,
    fonts: Option<Fonts>,
    painter: Option<Painter>,
}

thread_local! {
    static APP: RefCell<App> = RefCell::new(App {
        main: null_mut(),
        overlay: null_mut(),
        mode: Mode::Rain,
        level: 3,
        scene: None,
        canvas: None,
        origin: (0, 0),
        last_tick: 0,
        frame: 0,
        work_ms: 0.0,
        frame_ms: FRAME_FAST_MS,
        paused: false,
        status: String::from("Idle"),
        hover: Hit::None,
        pressed: Hit::None,
        layout: Layout { scale: 1.0 },
        fonts: None,
        painter: None,
    });
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn repaint(hwnd: HWND) {
    if !hwnd.is_null() {
        unsafe { InvalidateRect(hwnd, null(), 0) };
    }
}

// ---------------------------------------------------------------------------
// actions
// ---------------------------------------------------------------------------

fn running() -> bool {
    APP.with(|a| !a.borrow().overlay.is_null())
}

fn update_status() {
    let text = APP.with(|a| {
        let a = a.borrow();
        match a.scene.as_ref() {
            None => format!(
                "Idle - {} at intensity {}/{}",
                a.mode.label().to_lowercase(),
                a.level,
                MAX_LEVEL
            ),
            Some(_) if a.paused => {
                "Paused - a fullscreen app is in front, using no CPU".to_string()
            }
            Some(s) if matches!(a.mode, Mode::Snow | Mode::Autumn) => format!(
                "{} {} - {} settled on {} ledges - {:.1} ms/frame at {} fps",
                s.particles(),
                a.mode.noun(),
                s.settled(),
                s.ledges(),
                a.work_ms,
                1000 / a.frame_ms.max(1),
            ),
            Some(s) => format!(
                "{} {} - {:.1} ms/frame at {} fps",
                s.particles(),
                a.mode.noun(),
                a.work_ms,
                1000 / a.frame_ms.max(1),
            ),
        }
    });
    let main = APP.with(|a| {
        a.borrow_mut().status = text;
        a.borrow().main
    });
    repaint(main);
}

unsafe fn start() {
    if running() {
        return;
    }
    let ox = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let oy = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let w = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
    let h = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);

    let Some(canvas) = Canvas::new(w, h) else {
        APP.with(|a| a.borrow_mut().status = "Could not allocate the overlay bitmap".into());
        return;
    };

    let hinst = GetModuleHandleW(null());
    let class = wide("DesktopWeatherOverlay");
    let title = wide("Desktop Weather overlay");
    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        class.as_ptr(),
        title.as_ptr(),
        WS_POPUP,
        ox,
        oy,
        w,
        h,
        null_mut(),
        null_mut(),
        hinst as _,
        null_mut(),
    );
    if hwnd.is_null() {
        APP.with(|a| a.borrow_mut().status = "Could not create the overlay window".into());
        return;
    }

    let (mode, level) = APP.with(|a| {
        let a = a.borrow();
        (a.mode, a.level)
    });
    // The overlay covers the whole screen, so it must never count as a snow ledge.
    let scene = Scene::new(w, h, mode, level, [hwnd as isize, 0], now_ms());

    APP.with(|a| {
        let mut a = a.borrow_mut();
        a.overlay = hwnd;
        a.canvas = Some(canvas);
        a.scene = Some(scene);
        a.origin = (ox, oy);
        a.last_tick = now_ms();
        a.frame = 0;
        a.work_ms = 0.0;
        a.frame_ms = FRAME_FAST_MS;
        a.paused = false;
    });

    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    SetTimer(hwnd, ID_TIMER, FRAME_FAST_MS, None);
    tick();
    update_status();
}

unsafe fn stop() {
    // Clear the shared state before destroying the window: WM_DESTROY arrives
    // synchronously and must not find a live borrow.
    let (hwnd, scene, canvas) = APP.with(|a| {
        let mut a = a.borrow_mut();
        let h = a.overlay;
        a.overlay = null_mut();
        (h, a.scene.take(), a.canvas.take())
    });
    drop(scene);
    drop(canvas);
    if !hwnd.is_null() {
        KillTimer(hwnd, ID_TIMER);
        ShowWindow(hwnd, SW_HIDE);
        DestroyWindow(hwnd);
    }
    update_status();
}

fn set_mode(i: usize) {
    let mode = Mode::ALL[i.min(Mode::ALL.len() - 1)];
    let main = APP.with(|a| {
        let mut a = a.borrow_mut();
        a.mode = mode;
        if let Some(s) = a.scene.as_mut() {
            s.set_mode(mode);
        }
        a.main
    });
    repaint(main);
    update_status();
}

fn set_level(level: i32) {
    let level = level.clamp(MIN_LEVEL, MAX_LEVEL);
    let main = APP.with(|a| {
        let mut a = a.borrow_mut();
        a.level = level;
        if let Some(s) = a.scene.as_mut() {
            s.set_level(level);
        }
        a.main
    });
    repaint(main);
    update_status();
}

unsafe fn tick() {
    let (hwnd, main, origin, was_paused) = APP.with(|a| {
        let a = a.borrow();
        (a.overlay, a.main, a.origin, a.paused)
    });
    if hwnd.is_null() {
        return;
    }

    let now = now_ms();
    let (dt, frame) = APP.with(|a| {
        let mut a = a.borrow_mut();
        let prev = a.last_tick;
        a.last_tick = now;
        a.frame += 1;
        (
            (now.saturating_sub(prev) as f32 / 1000.0).clamp(0.001, 0.05),
            a.frame,
        )
    });

    // A game or a video playing fullscreen owns the machine; get out of its way
    // entirely rather than compositing a screen-sized layer it will never show.
    if frame % 30 == 0 || was_paused {
        let paused = fullscreen_app_in_front(&[hwnd, main]);
        if paused != was_paused {
            APP.with(|a| a.borrow_mut().paused = paused);
            if paused {
                ShowWindow(hwnd, SW_HIDE);
                set_frame_pace(hwnd, FRAME_PAUSED_MS);
            } else {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                set_frame_pace(hwnd, FRAME_FAST_MS);
                APP.with(|a| a.borrow_mut().work_ms = 0.0);
            }
            update_status();
        }
        if paused {
            return;
        }
    }

    let started = std::time::Instant::now();

    // Take the scene and canvas out while stepping: never hold a borrow across a
    // Win32 call that could dispatch another message.
    let taken = APP.with(|a| {
        let mut a = a.borrow_mut();
        (a.scene.take(), a.canvas.take())
    });
    if let (Some(mut scene), Some(canvas)) = taken {
        scene.step(dt, origin);
        scene.draw(&canvas);
        canvas.present(hwnd, origin.0, origin.1);
        APP.with(|a| {
            let mut a = a.borrow_mut();
            a.scene = Some(scene);
            a.canvas = Some(canvas);
        });
    }

    // Keep the frame cost inside its budget by trading frame rate for headroom.
    let ms = started.elapsed().as_secs_f32() * 1000.0;
    let (avg, pace) = APP.with(|a| {
        let mut a = a.borrow_mut();
        a.work_ms = if a.work_ms == 0.0 {
            ms
        } else {
            a.work_ms * 0.9 + ms * 0.1
        };
        (a.work_ms, a.frame_ms)
    });
    if avg > BUDGET_MS && pace == FRAME_FAST_MS {
        set_frame_pace(hwnd, FRAME_SLOW_MS);
    } else if avg < BUDGET_MS * 0.6 && pace == FRAME_SLOW_MS {
        set_frame_pace(hwnd, FRAME_FAST_MS);
    }

    if frame % 60 == 0 {
        update_status();
    }
}

fn set_frame_pace(hwnd: HWND, ms: u32) {
    let changed = APP.with(|a| {
        let mut a = a.borrow_mut();
        let changed = a.frame_ms != ms;
        a.frame_ms = ms;
        changed
    });
    if changed && !hwnd.is_null() {
        unsafe { SetTimer(hwnd, ID_TIMER, ms, None) };
    }
}

/// True when a real fullscreen app owns the screen and we should get out of the way.
///
/// Note what this deliberately does *not* use: `SHQueryUserNotificationState`'s
/// QUNS_BUSY. That reports "a fullscreen app is running" - and our own screen-sized
/// topmost overlay qualifies, so trusting it makes the app pause itself, unpause when
/// hiding clears the condition, and oscillate. Only the D3D answer is safe, because an
/// exclusive-fullscreen game is something we cannot be.
///
/// The rest is decided from the foreground window: it must not be ours, must cover its
/// whole monitor, and must not merely be *maximised* - otherwise every maximised
/// window would count as fullscreen on a desktop with an auto-hiding taskbar.
unsafe fn fullscreen_app_in_front(ours: &[HWND]) -> bool {
    let mut state = 0;
    if SHQueryUserNotificationState(&mut state) == 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN {
        return true;
    }

    let fg = GetForegroundWindow();
    if fg.is_null() || ours.contains(&fg) {
        return false;
    }

    let mut place: WINDOWPLACEMENT = zeroed();
    place.length = size_of::<WINDOWPLACEMENT>() as u32;
    if GetWindowPlacement(fg, &mut place) != 0 && place.showCmd == SW_SHOWMAXIMIZED as u32 {
        return false;
    }

    let mut class = [0u16; 64];
    let n = GetClassNameW(fg, class.as_mut_ptr(), class.len() as i32);
    let class = String::from_utf16_lossy(&class[..n.max(0) as usize]);
    if matches!(
        class.as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Windows.UI.Core.CoreWindow"
    ) {
        return false;
    }

    let mut r: RECT = zeroed();
    if GetWindowRect(fg, &mut r) == 0 {
        return false;
    }
    let mut info: MONITORINFO = zeroed();
    info.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST), &mut info) == 0 {
        return false;
    }
    let m = info.rcMonitor;
    r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
}

// ---------------------------------------------------------------------------
// windows
// ---------------------------------------------------------------------------

unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            tick();
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn rebuild_visuals(hwnd: HWND, dpi: u32) {
    let scale = (dpi as f32 / 96.0).max(1.0);
    let layout = Layout::new(scale);
    let (w, h) = (layout.width(), layout.height());
    let fonts = Fonts::new(scale);
    let painter = Painter::new(w, h);

    APP.with(|a| {
        let mut a = a.borrow_mut();
        a.layout = layout;
        a.fonts = Some(fonts);
        a.painter = painter;
    });

    let mut r = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    AdjustWindowRect(&mut r, window_style(), 0);
    SetWindowPos(
        hwnd,
        null_mut(),
        0,
        0,
        r.right - r.left,
        r.bottom - r.top,
        SWP_NOMOVE | SWP_NOZORDER,
    );
    repaint(hwnd);
}

fn window_style() -> u32 {
    WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_VISIBLE
}

unsafe fn set_hover(hwnd: HWND, hit: Hit) {
    let changed = APP.with(|a| {
        let mut a = a.borrow_mut();
        let changed = a.hover != hit;
        a.hover = hit;
        changed
    });
    if changed {
        repaint(hwnd);
    }
}

unsafe extern "system" fn main_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            APP.with(|a| a.borrow_mut().main = hwnd);

            // Dark title bar to match the panel (attribute 20 on modern Windows 10+,
            // 19 on the first builds that had it).
            let on: BOOL = 1;
            let ptr = &on as *const BOOL as *const c_void;
            let size = size_of::<BOOL>() as u32;
            if DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, ptr, size) != 0 {
                DwmSetWindowAttribute(hwnd, 19, ptr, size);
            }

            let hinst = GetModuleHandleW(null());
            let icon = LoadIconW(hinst as _, ICON_ID as usize as *const u16);
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
            }

            rebuild_visuals(hwnd, GetDpiForWindow(hwnd));
            update_status();
            0
        }
        WM_ERASEBKGND => 1, // the whole client area is repainted every WM_PAINT
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            APP.with(|a| {
                let a = a.borrow();
                if let (Some(p), Some(f)) = (a.painter.as_ref(), a.fonts.as_ref()) {
                    let view = View {
                        mode: a.mode,
                        level: a.level,
                        running: !a.overlay.is_null(),
                        hover: a.hover,
                        pressed: a.pressed,
                        status: &a.status,
                    };
                    ui::paint(p, &a.layout, f, &view);
                    p.blit(hdc);
                }
            });
            EndPaint(hwnd, &ps);
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = (loword(lparam), hiword(lparam));
            let hit = APP.with(|a| a.borrow().layout.hit(x, y));
            set_hover(hwnd, hit);
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut tme);
            0
        }
        WM_MOUSELEAVE => {
            set_hover(hwnd, Hit::None);
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = (loword(lparam), hiword(lparam));
            let hit = APP.with(|a| a.borrow().layout.hit(x, y));
            APP.with(|a| a.borrow_mut().pressed = hit);
            repaint(hwnd);
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = (loword(lparam), hiword(lparam));
            let hit = APP.with(|a| a.borrow().layout.hit(x, y));
            let pressed = APP.with(|a| {
                let mut a = a.borrow_mut();
                let p = a.pressed;
                a.pressed = Hit::None;
                p
            });
            repaint(hwnd);
            if pressed == hit {
                match hit {
                    Hit::Mode(i) => set_mode(i),
                    Hit::Level(n) => set_level(n),
                    Hit::Primary => {
                        if running() {
                            stop()
                        } else {
                            start()
                        }
                    }
                    Hit::None => {}
                }
            }
            0
        }
        WM_DPICHANGED => {
            rebuild_visuals(hwnd, (wparam & 0xFFFF) as u32);
            0
        }
        WM_DESTROY => {
            stop();
            APP.with(|a| {
                let mut a = a.borrow_mut();
                a.painter = None;
                a.fonts = None;
            });
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn loword(v: LPARAM) -> i32 {
    (v & 0xFFFF) as i16 as i32
}

fn hiword(v: LPARAM) -> i32 {
    ((v >> 16) & 0xFFFF) as i16 as i32
}

fn main() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // Decoration should never outrank real work: at below-normal priority the
        // scheduler hands our frames whatever is left after the foreground app.
        SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);

        let hinst = GetModuleHandleW(null());
        let cursor = LoadCursorW(null_mut(), IDC_ARROW);
        let icon = LoadIconW(hinst as _, ICON_ID as usize as *const u16);

        let main_class = wide("DesktopWeatherMain");
        let mut wc: WNDCLASSEXW = zeroed();
        wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(main_proc);
        wc.hInstance = hinst as _;
        wc.hCursor = cursor;
        wc.hIcon = icon;
        wc.hIconSm = icon;
        wc.lpszClassName = main_class.as_ptr();
        RegisterClassExW(&wc);

        let overlay_class = wide("DesktopWeatherOverlay");
        let mut wc2: WNDCLASSEXW = zeroed();
        wc2.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc2.lpfnWndProc = Some(overlay_proc);
        wc2.hInstance = hinst as _;
        wc2.hCursor = cursor;
        wc2.lpszClassName = overlay_class.as_ptr();
        RegisterClassExW(&wc2);

        let mut r = RECT {
            left: 0,
            top: 0,
            right: ui::BASE_W,
            bottom: ui::BASE_H,
        };
        AdjustWindowRect(&mut r, window_style(), 0);
        let title = wide("Desktop Weather");
        let hwnd = CreateWindowExW(
            0,
            main_class.as_ptr(),
            title.as_ptr(),
            window_style(),
            100,
            100,
            r.right - r.left,
            r.bottom - r.top,
            null_mut(),
            null_mut(),
            hinst as _,
            null_mut(),
        );
        if hwnd.is_null() {
            return;
        }

        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
