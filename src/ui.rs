//! The control window: a dark, custom-painted panel with three mode cards, an
//! intensity meter and a primary action button.
//!
//! Nothing here is a stock control. Everything is rasterised by hand into an offscreen
//! DIB - shapes via signed-distance coverage (so they are antialiased), text via GDI -
//! and blitted in one go, which keeps it flicker-free and consistent at any DPI.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
    DIB_RGB_COLORS, DT_LEFT, DT_SINGLELINE, DT_TOP, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HBITMAP,
    HDC, HFONT, HGDIOBJ, SRCCOPY, TRANSPARENT, VARIABLE_PITCH,
};

use crate::scene::{Mode, MAX_LEVEL};

// Design-unit palette (all layout numbers below are at 96 dpi and get scaled).
const BG: [u8; 3] = [20, 22, 28];
const CARD: [u8; 3] = [28, 32, 41];
const CARD_HOVER: [u8; 3] = [36, 41, 52];
const CARD_LINE: [u8; 3] = [48, 54, 68];
const TEXT: [u8; 3] = [231, 235, 242];
const MUTED: [u8; 3] = [126, 135, 155];
const TRACK: [u8; 3] = [38, 43, 54];

pub const BASE_W: i32 = 524;
pub const BASE_H: i32 = 456;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    None,
    Mode(usize),
    Level(i32),
    Primary,
}

#[derive(Clone, Copy)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    fn cx(&self) -> f32 {
        self.x as f32 + self.w as f32 * 0.5
    }
}

/// Layout in device pixels for a given DPI scale.
pub struct Layout {
    pub scale: f32,
}

impl Layout {
    pub fn new(scale: f32) -> Layout {
        Layout { scale }
    }
    fn s(&self, v: i32) -> i32 {
        (v as f32 * self.scale).round() as i32
    }
    pub fn width(&self) -> i32 {
        self.s(BASE_W)
    }
    pub fn height(&self) -> i32 {
        self.s(BASE_H)
    }
    /// Six modes in a 3x2 grid: weather on the top row, seasons below.
    pub fn card(&self, i: usize) -> Rect {
        let (col, row) = ((i % 3) as i32, (i / 3) as i32);
        Rect {
            x: self.s(20 + col * 166),
            y: self.s(78 + row * 118),
            w: self.s(152),
            h: self.s(104),
        }
    }
    pub fn level(&self, i: i32) -> Rect {
        Rect {
            x: self.s(272 + i * 48),
            y: self.s(318),
            w: self.s(40),
            h: self.s(14),
        }
    }
    pub fn primary(&self) -> Rect {
        Rect {
            x: self.s(20),
            y: self.s(354),
            w: self.s(484),
            h: self.s(48),
        }
    }
    pub fn hit(&self, x: i32, y: i32) -> Hit {
        for i in 0..Mode::ALL.len() {
            if self.card(i).contains(x, y) {
                return Hit::Mode(i);
            }
        }
        for i in 0..MAX_LEVEL {
            let mut r = self.level(i);
            r.y -= self.s(8); // generous vertical target for a 14px bar
            r.h += self.s(16);
            if r.contains(x, y) {
                return Hit::Level(i + 1);
            }
        }
        if self.primary().contains(x, y) {
            return Hit::Primary;
        }
        Hit::None
    }
}

/// Offscreen 32-bit surface with antialiased shape drawing and GDI text.
pub struct Painter {
    w: i32,
    h: i32,
    bits: *mut u32,
    hbmp: HBITMAP,
    hdc: HDC,
}

impl Painter {
    pub unsafe fn new(w: i32, h: i32) -> Option<Painter> {
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut bits: *mut c_void = null_mut();
        let hbmp = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if hbmp.is_null() || bits.is_null() {
            return None;
        }
        let hdc = CreateCompatibleDC(null_mut());
        if hdc.is_null() {
            DeleteObject(hbmp as HGDIOBJ);
            return None;
        }
        SelectObject(hdc, hbmp as HGDIOBJ);
        Some(Painter {
            w,
            h,
            bits: bits as *mut u32,
            hbmp,
            hdc,
        })
    }

    #[inline]
    fn blend(&self, x: i32, y: i32, c: [u8; 3], a: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a <= 0.002 {
            return;
        }
        let a = a.min(1.0);
        let idx = (y * self.w + x) as usize;
        unsafe {
            let p = *self.bits.add(idx);
            let mix = |dst: u32, src: u8| -> u32 {
                (dst as f32 + (src as f32 - dst as f32) * a).round() as u32 & 0xFF
            };
            let b = mix(p & 0xFF, c[2]);
            let g = mix((p >> 8) & 0xFF, c[1]);
            let r = mix((p >> 16) & 0xFF, c[0]);
            *self.bits.add(idx) = 0xFF00_0000 | (r << 16) | (g << 8) | b;
        }
    }

    pub fn fill(&self, c: [u8; 3]) {
        let v = 0xFF00_0000 | ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32;
        for i in 0..(self.w * self.h) as usize {
            unsafe { *self.bits.add(i) = v }
        }
    }

    /// Signed distance from a point to a rounded rectangle (negative inside).
    fn rrect_sdf(px: f32, py: f32, r: Rect, rad: f32) -> f32 {
        let hw = r.w as f32 * 0.5;
        let hh = r.h as f32 * 0.5;
        let cx = r.x as f32 + hw;
        let cy = r.y as f32 + hh;
        let dx = (px - cx).abs() - (hw - rad);
        let dy = (py - cy).abs() - (hh - rad);
        let ox = dx.max(0.0);
        let oy = dy.max(0.0);
        (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - rad
    }

    pub fn rrect(&self, r: Rect, rad: f32, c: [u8; 3], a: f32) {
        for y in (r.y - 1)..(r.y + r.h + 1) {
            for x in (r.x - 1)..(r.x + r.w + 1) {
                let d = Self::rrect_sdf(x as f32 + 0.5, y as f32 + 0.5, r, rad);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, c, a * cov);
                }
            }
        }
    }

    pub fn rrect_outline(&self, r: Rect, rad: f32, thick: f32, c: [u8; 3], a: f32) {
        for y in (r.y - 2)..(r.y + r.h + 2) {
            for x in (r.x - 2)..(r.x + r.w + 2) {
                let d = Self::rrect_sdf(x as f32 + 0.5, y as f32 + 0.5, r, rad).abs();
                let cov = (0.5 - (d - thick * 0.5)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, c, a * cov);
                }
            }
        }
    }

    pub fn disc(&self, cx: f32, cy: f32, rad: f32, c: [u8; 3], a: f32) {
        let x0 = (cx - rad - 1.0).floor() as i32;
        let x1 = (cx + rad + 1.0).ceil() as i32;
        let y0 = (cy - rad - 1.0).floor() as i32;
        let y1 = (cy + rad + 1.0).ceil() as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let cov = (rad + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, c, a * cov);
                }
            }
        }
    }

    pub fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, thick: f32, c: [u8; 3], a: f32) {
        let pad = thick + 2.0;
        let bx0 = (x0.min(x1) - pad).floor() as i32;
        let bx1 = (x0.max(x1) + pad).ceil() as i32;
        let by0 = (y0.min(y1) - pad).floor() as i32;
        let by1 = (y0.max(y1) + pad).ceil() as i32;
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len2 = (dx * dx + dy * dy).max(0.0001);
        for y in by0..=by1 {
            for x in bx0..=bx1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let t = (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0);
                let qx = x0 + dx * t - px;
                let qy = y0 + dy * t - py;
                let cov = (thick * 0.5 + 0.5 - (qx * qx + qy * qy).sqrt()).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, c, a * cov);
                }
            }
        }
    }

    /// Filled polygon, 3x3 supersampled - only used for the volcano glyph.
    pub fn poly(&self, pts: &[(f32, f32)], c: [u8; 3], a: f32) {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in pts {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        for y in (y0.floor() as i32)..=(y1.ceil() as i32) {
            for x in (x0.floor() as i32)..=(x1.ceil() as i32) {
                let mut inside = 0;
                for sy in 0..3 {
                    for sx in 0..3 {
                        let px = x as f32 + (sx as f32 + 0.5) / 3.0;
                        let py = y as f32 + (sy as f32 + 0.5) / 3.0;
                        if point_in_poly(px, py, pts) {
                            inside += 1;
                        }
                    }
                }
                if inside > 0 {
                    self.blend(x, y, c, a * inside as f32 / 9.0);
                }
            }
        }
    }

    pub unsafe fn text(&self, font: HFONT, c: [u8; 3], r: Rect, s: &str, center: bool) {
        SelectObject(self.hdc, font as HGDIOBJ);
        SetBkMode(self.hdc, TRANSPARENT as i32);
        SetTextColor(
            self.hdc,
            (c[0] as u32) | ((c[1] as u32) << 8) | ((c[2] as u32) << 16),
        );
        let mut rect = RECT {
            left: r.x,
            top: r.y,
            right: r.x + r.w,
            bottom: r.y + r.h,
        };
        let mut wide: Vec<u16> = s.encode_utf16().collect();
        // DT_CENTER | DT_VCENTER = 1 | 4, and both need DT_SINGLELINE.
        let flags = if center {
            DT_SINGLELINE | 0x0000_0001 | 0x0000_0004
        } else {
            DT_LEFT | DT_TOP | DT_SINGLELINE
        };
        DrawTextW(
            self.hdc,
            wide.as_mut_ptr(),
            wide.len() as i32,
            &mut rect,
            flags,
        );
    }

    pub unsafe fn blit(&self, dst: HDC) {
        BitBlt(dst, 0, 0, self.w, self.h, self.hdc, 0, 0, SRCCOPY);
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.hdc);
            DeleteObject(self.hbmp as HGDIOBJ);
        }
    }
}

fn point_in_poly(px: f32, py: f32, pts: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub struct Fonts {
    pub title: HFONT,
    pub body: HFONT,
    pub small: HFONT,
    pub button: HFONT,
}

impl Fonts {
    pub unsafe fn new(scale: f32) -> Fonts {
        let px = |v: f32| -(v * scale) as i32;
        Fonts {
            title: font(px(17.0), FW_SEMIBOLD),
            body: font(px(12.5), FW_SEMIBOLD),
            small: font(px(11.5), FW_NORMAL),
            button: font(px(14.0), FW_SEMIBOLD),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for f in [self.title, self.body, self.small, self.button] {
                DeleteObject(f as HGDIOBJ);
            }
        }
    }
}

unsafe fn font(height: i32, weight: u32) -> HFONT {
    let face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
    CreateFontW(
        height,
        0,
        0,
        0,
        weight as i32,
        0,
        0,
        0,
        0,
        0,
        0,
        CLEARTYPE_QUALITY as u32,
        (VARIABLE_PITCH | FF_DONTCARE) as u32,
        face.as_ptr(),
    )
}

/// Everything the panel needs to know to draw itself.
pub struct View<'a> {
    pub mode: Mode,
    pub level: i32,
    pub running: bool,
    pub hover: Hit,
    pub pressed: Hit,
    pub status: &'a str,
}

pub unsafe fn paint(p: &Painter, l: &Layout, f: &Fonts, v: &View) {
    let s = |x: i32| (x as f32 * l.scale).round() as i32;
    p.fill(BG);

    let accent = v.mode.accent();

    p.text(
        f.title,
        TEXT,
        Rect {
            x: s(20),
            y: s(20),
            w: s(300),
            h: s(26),
        },
        "Desktop Weather",
        false,
    );
    p.text(
        f.small,
        MUTED,
        Rect {
            x: s(20),
            y: s(48),
            w: s(420),
            h: s(20),
        },
        "Pick a mood. It plays over everything, click-through.",
        false,
    );

    // --- mode cards -------------------------------------------------------
    for (i, mode) in Mode::ALL.iter().enumerate() {
        let r = l.card(i);
        let selected = *mode == v.mode;
        let hovered = v.hover == Hit::Mode(i);
        let fill = if hovered && !selected { CARD_HOVER } else { CARD };
        p.rrect(r, s(12) as f32, fill, 1.0);
        if selected {
            p.rrect(r, s(12) as f32, accent, 0.10);
            p.rrect_outline(r, s(12) as f32, s(2) as f32, accent, 1.0);
        } else {
            p.rrect_outline(r, s(12) as f32, 1.0, CARD_LINE, 1.0);
        }

        glyph(p, *mode, r.cx(), r.y as f32 + s(38) as f32, l.scale, selected);

        p.text(
            f.body,
            if selected { TEXT } else { MUTED },
            Rect {
                x: r.x,
                y: r.y + s(64),
                w: r.w,
                h: s(18),
            },
            mode.label(),
            true,
        );
        p.text(
            f.small,
            MUTED,
            Rect {
                x: r.x,
                y: r.y + s(82),
                w: r.w,
                h: s(16),
            },
            mode.blurb(),
            true,
        );
    }

    // --- intensity --------------------------------------------------------
    p.text(
        f.body,
        MUTED,
        Rect {
            x: s(20),
            y: s(318),
            w: s(160),
            h: s(18),
        },
        "Intensity",
        false,
    );
    for i in 0..MAX_LEVEL {
        let r = l.level(i);
        let on = i < v.level;
        let hot = matches!(v.hover, Hit::Level(n) if n == i + 1);
        p.rrect(r, r.h as f32 * 0.5, if on { accent } else { TRACK }, 1.0);
        if hot && !on {
            p.rrect(r, r.h as f32 * 0.5, accent, 0.35);
        }
    }

    // --- primary button ---------------------------------------------------
    let r = l.primary();
    let held = v.pressed == Hit::Primary && v.hover == Hit::Primary;
    let rad = s(12) as f32;
    if v.running {
        p.rrect(r, rad, if held { CARD } else { CARD_HOVER }, 1.0);
        p.rrect_outline(r, rad, s(2) as f32, accent, 0.9);
        p.text(f.button, TEXT, r, "Stop", true);
    } else {
        let fill = if held {
            shade(accent, 0.82)
        } else if v.hover == Hit::Primary {
            shade(accent, 1.08)
        } else {
            accent
        };
        p.rrect(r, rad, fill, 1.0);
        p.text(f.button, [16, 18, 24], r, "Start", true);
    }

    p.text(
        f.small,
        MUTED,
        Rect {
            x: s(20),
            y: s(416),
            w: s(486),
            h: s(18),
        },
        v.status,
        false,
    );
}

fn shade(c: [u8; 3], k: f32) -> [u8; 3] {
    [
        (c[0] as f32 * k).clamp(0.0, 255.0) as u8,
        (c[1] as f32 * k).clamp(0.0, 255.0) as u8,
        (c[2] as f32 * k).clamp(0.0, 255.0) as u8,
    ]
}

/// The little icon on each card, drawn to scale around (cx, cy).
fn glyph(p: &Painter, mode: Mode, cx: f32, cy: f32, scale: f32, lit: bool) {
    let u = scale; // 1 design pixel
    let accent = mode.accent();
    let body = if lit { [214u8, 224, 240] } else { [138, 148, 168] };

    match mode {
        Mode::Rain => {
            p.disc(cx - 9.0 * u, cy - 2.0 * u, 8.0 * u, body, 1.0);
            p.disc(cx + 1.0 * u, cy - 7.0 * u, 11.0 * u, body, 1.0);
            p.disc(cx + 12.0 * u, cy - 1.0 * u, 7.5 * u, body, 1.0);
            p.rrect(
                Rect {
                    x: (cx - 17.0 * u) as i32,
                    y: (cy - 1.0 * u) as i32,
                    w: (34.0 * u) as i32,
                    h: (7.0 * u) as i32,
                },
                3.0 * u,
                body,
                1.0,
            );
            for (i, dx) in [-10.0f32, 0.0, 10.0].iter().enumerate() {
                let x = cx + dx * u;
                let y = cy + 10.0 * u + (i as f32 % 2.0) * 2.0 * u;
                p.line(x, y, x - 3.0 * u, y + 9.0 * u, 2.4 * u, accent, 1.0);
            }
        }
        Mode::Snow => {
            let r = 15.0 * u;
            for i in 0..3 {
                let a = std::f32::consts::PI * i as f32 / 3.0;
                let (dx, dy) = (a.cos() * r, a.sin() * r);
                p.line(cx - dx, cy - dy, cx + dx, cy + dy, 2.6 * u, body, 1.0);
            }
            for i in 0..6 {
                let a = std::f32::consts::PI * i as f32 / 3.0;
                let ex = cx + a.cos() * r * 0.62;
                let ey = cy + a.sin() * r * 0.62;
                for s in [-0.7f32, 0.7] {
                    let b = a + s;
                    p.line(
                        ex,
                        ey,
                        ex + b.cos() * 6.0 * u,
                        ey + b.sin() * 6.0 * u,
                        2.0 * u,
                        body,
                        1.0,
                    );
                }
            }
            p.disc(cx, cy, 3.0 * u, [255, 255, 255], if lit { 1.0 } else { 0.6 });
        }
        Mode::Spring => {
            // A five-petal blossom with a sunny middle.
            let petal = if lit { [255u8, 196, 220] } else { [176, 140, 158] };
            for i in 0..5 {
                let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * i as f32 / 5.0;
                p.disc(cx + a.cos() * 8.5 * u, cy + a.sin() * 8.5 * u, 6.0 * u, petal, 1.0);
            }
            p.disc(
                cx,
                cy,
                4.2 * u,
                if lit { [255, 214, 130] } else { [150, 138, 112] },
                1.0,
            );
            // a petal already drifting away
            p.disc(cx + 15.0 * u, cy + 13.0 * u, 3.0 * u, petal, 0.75);
        }
        Mode::Summer => {
            // Fireflies over grass.
            for (dx, dy, r, a) in [
                (-11.0f32, -10.0f32, 3.4f32, 1.0f32),
                (7.0, -15.0, 2.4, 0.8),
                (13.0, 0.0, 2.0, 0.6),
                (-4.0, 2.0, 2.8, 0.9),
            ] {
                let (gx, gy) = (cx + dx * u, cy + dy * u);
                p.disc(gx, gy, r * 2.6 * u, accent, 0.16 * a);
                p.disc(gx, gy, r * u, if lit { [245, 255, 190] } else { accent }, a);
            }
            for (dx, lean) in [(-14.0f32, 4.0f32), (-6.0, -3.0), (4.0, 3.0), (12.0, -4.0)] {
                p.line(
                    cx + dx * u,
                    cy + 19.0 * u,
                    cx + (dx + lean) * u,
                    cy + 6.0 * u,
                    2.0 * u,
                    if lit { [120, 170, 110] } else { [96, 116, 96] },
                    1.0,
                );
            }
        }
        Mode::Autumn => {
            let leaf = if lit { accent } else { [150, 122, 92] };
            p.poly(
                &[
                    (cx, cy - 15.0 * u),
                    (cx + 11.0 * u, cy - 1.0 * u),
                    (cx, cy + 13.0 * u),
                    (cx - 11.0 * u, cy - 1.0 * u),
                ],
                leaf,
                1.0,
            );
            p.line(cx, cy - 13.0 * u, cx, cy + 19.0 * u, 1.8 * u, [122, 84, 52], 1.0);
            // one already down, resting
            p.poly(
                &[
                    (cx - 4.0 * u, cy + 17.0 * u),
                    (cx + 6.0 * u, cy + 14.0 * u),
                    (cx + 15.0 * u, cy + 19.0 * u),
                    (cx + 5.0 * u, cy + 21.0 * u),
                ],
                leaf,
                0.8,
            );
        }
        Mode::Storm => {
            // Same cloud as rain, but heavier, with a bolt struck through it.
            p.disc(cx - 9.0 * u, cy - 4.0 * u, 8.0 * u, body, 1.0);
            p.disc(cx + 1.0 * u, cy - 9.0 * u, 11.0 * u, body, 1.0);
            p.disc(cx + 12.0 * u, cy - 3.0 * u, 7.5 * u, body, 1.0);
            p.rrect(
                Rect {
                    x: (cx - 17.0 * u) as i32,
                    y: (cy - 3.0 * u) as i32,
                    w: (34.0 * u) as i32,
                    h: (7.0 * u) as i32,
                },
                3.0 * u,
                body,
                1.0,
            );
            p.poly(
                &[
                    (cx + 3.0 * u, cy + 3.0 * u),
                    (cx - 5.0 * u, cy + 3.0 * u),
                    (cx - 1.0 * u, cy + 11.0 * u),
                    (cx - 6.0 * u, cy + 11.0 * u),
                    (cx + 4.0 * u, cy + 22.0 * u),
                    (cx + 1.0 * u, cy + 13.0 * u),
                    (cx + 6.0 * u, cy + 13.0 * u),
                ],
                if lit { [255, 236, 150] } else { accent },
                1.0,
            );
            for dx in [-13.0f32, 11.0] {
                p.line(
                    cx + dx * u,
                    cy + 6.0 * u,
                    cx + (dx - 2.0) * u,
                    cy + 13.0 * u,
                    2.0 * u,
                    accent,
                    0.9,
                );
            }
        }
    }
}
