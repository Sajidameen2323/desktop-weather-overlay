//! The overlay's drawing surface: a 32-bit top-down DIB that gets handed to
//! `UpdateLayeredWindow` every frame.
//!
//! Pixels are stored **premultiplied** (`b*a, g*a, r*a, a`) because that is what
//! `ULW_ALPHA` expects, and everything blends **additively** so crossing streaks and
//! a raindrop crossing a lightning channel brightens instead of fighting over the pixel.

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC, HGDIOBJ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

pub type Rgb = [f32; 3];

pub struct Canvas {
    pub w: i32,
    pub h: i32,
    bits: *mut u32,
    hbmp: HBITMAP,
    hdc: HDC,
}

impl Canvas {
    pub unsafe fn new(w: i32, h: i32) -> Option<Canvas> {
        let mut bmi: BITMAPINFO = zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // negative => top-down rows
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
        Some(Canvas {
            w,
            h,
            bits: bits as *mut u32,
            hbmp,
            hdc,
        })
    }

    pub fn clear(&self) {
        unsafe { std::ptr::write_bytes(self.bits, 0, (self.w * self.h) as usize) }
    }

    #[inline]
    pub fn plot(&self, x: i32, y: i32, c: Rgb, a: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a <= 0.004 {
            return;
        }
        let a = if a > 1.0 { 1.0 } else { a };
        let idx = (y * self.w + x) as usize;
        unsafe {
            let p = *self.bits.add(idx);
            let b = ((p & 0xFF) + (c[2] * a) as u32).min(255);
            let g = (((p >> 8) & 0xFF) + (c[1] * a) as u32).min(255);
            let r = (((p >> 16) & 0xFF) + (c[0] * a) as u32).min(255);
            let al = (((p >> 24) & 0xFF) + (255.0 * a) as u32).min(255);
            *self.bits.add(idx) = (al << 24) | (r << 16) | (g << 8) | b;
        }
    }

    /// Antialiased line whose alpha fades from `a` at (x0,y0) to `a * tail` at (x1,y1).
    /// Every raindrop is one of these.
    pub fn streak(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgb, a: f32, tail: f32) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let steps = dx.abs().max(dy.abs()).ceil().max(1.0);
        let n = steps as i32;
        for i in 0..=n {
            let t = i as f32 / steps;
            let alpha = a * (1.0 - t * (1.0 - tail));
            let (px, py) = (x0 + dx * t, y0 + dy * t);
            // Faint samples get one pixel instead of two: at this alpha the
            // antialiasing is below the noise floor, and streaks are the hot loop.
            if alpha < 0.22 {
                self.plot(px.round() as i32, py.round() as i32, c, alpha);
                continue;
            }
            if dy.abs() >= dx.abs() {
                // vertical-ish: antialias across x
                let fx = px.floor();
                let f = px - fx;
                self.plot(fx as i32, py.round() as i32, c, alpha * (1.0 - f));
                self.plot(fx as i32 + 1, py.round() as i32, c, alpha * f);
            } else {
                let fy = py.floor();
                let f = py - fy;
                self.plot(px.round() as i32, fy as i32, c, alpha * (1.0 - f));
                self.plot(px.round() as i32, fy as i32 + 1, c, alpha * f);
            }
        }
    }

    /// Antialiased filled circle - snowflakes and sunlit motes.
    pub fn dot(&self, cx: f32, cy: f32, r: f32, c: Rgb, a: f32) {
        let x0 = (cx - r - 1.0).floor() as i32;
        let x1 = (cx + r + 1.0).ceil() as i32;
        let y0 = (cy - r - 1.0).floor() as i32;
        let y1 = (cy + r + 1.0).ceil() as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let cov = (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.plot(x, y, c, a * cov);
                }
            }
        }
    }

    /// Antialiased filled ellipse at an angle - petals and leaves.
    pub fn ellipse(&self, cx: f32, cy: f32, rx: f32, ry: f32, angle: f32, c: Rgb, a: f32) {
        let (sin, cos) = angle.sin_cos();
        let reach = rx.max(ry) + 1.0;
        let soft = rx.min(ry).max(0.6);
        let x0 = (cx - reach).floor() as i32;
        let x1 = (cx + reach).ceil() as i32;
        let y0 = (cy - reach).floor() as i32;
        let y1 = (cy + reach).ceil() as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let u = (dx * cos + dy * sin) / rx;
                let v = (-dx * sin + dy * cos) / ry;
                let d = (u * u + v * v).sqrt();
                let cov = ((1.0 - d) * soft + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.plot(x, y, c, a * cov);
                }
            }
        }
    }

    /// Soft radial glow. Big and low-frequency, so it is rasterised in 2x2 blocks
    /// with a squared falloff - no per-pixel sqrt, a quarter of the writes, and at
    /// this softness the result is indistinguishable.
    pub fn glow(&self, cx: f32, cy: f32, r: f32, c: Rgb, a: f32) {
        let x0 = (cx - r).floor().max(0.0) as i32 & !1;
        let x1 = (cx + r).ceil().min(self.w as f32) as i32;
        let y0 = (cy - r).floor().max(0.0) as i32 & !1;
        let y1 = (cy + r).ceil().min(self.h as f32) as i32;
        let inv = 1.0 / r;
        let mut y = y0;
        while y < y1 {
            let dy = (y as f32 + 0.5 - cy) * inv;
            let dy2 = dy * dy;
            let mut x = x0;
            while x < x1 {
                let dx = (x as f32 + 0.5 - cx) * inv;
                let d2 = dx * dx + dy2;
                if d2 < 1.0 {
                    let f = 1.0 - d2;
                    let alpha = a * f * f;
                    self.plot(x, y, c, alpha);
                    self.plot(x + 1, y, c, alpha);
                    self.plot(x, y + 1, c, alpha);
                    self.plot(x + 1, y + 1, c, alpha);
                }
                x += 2;
            }
            y += 2;
        }
    }

    /// Antialiased line with width - lightning channels and their halos.
    pub fn thick_line(&self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Rgb, a: f32) {
        let pad = width * 0.5 + 1.0;
        let bx0 = (x0.min(x1) - pad).floor().max(0.0) as i32;
        let bx1 = (x0.max(x1) + pad).ceil().min(self.w as f32) as i32;
        let by0 = (y0.min(y1) - pad).floor().max(0.0) as i32;
        let by1 = (y0.max(y1) + pad).ceil().min(self.h as f32) as i32;
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len2 = (dx * dx + dy * dy).max(0.0001);
        for y in by0..by1 {
            for x in bx0..bx1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let t = (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0);
                let qx = x0 + dx * t - px;
                let qy = y0 + dy * t - py;
                let cov = (width * 0.5 + 0.5 - (qx * qx + qy * qy).sqrt()).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.plot(x, y, c, a * cov);
                }
            }
        }
    }

    /// Light the whole surface uniformly - the lightning flash washing over the
    /// desktop.
    ///
    /// **Only valid immediately after `clear`.** Because every pixel is still zero
    /// this is a plain store per pixel rather than a read-modify-write with four
    /// saturating adds, which is roughly three times faster over two million pixels,
    /// and additive blending doesn't care whether the flash goes down before or after
    /// the rain.
    pub fn wash_cleared(&self, c: Rgb, a: f32) {
        if a <= 0.004 {
            return;
        }
        let a = a.min(1.0);
        let v = (((255.0 * a) as u32) << 24)
            | (((c[0] * a) as u32) << 16)
            | (((c[1] * a) as u32) << 8)
            | ((c[2] * a) as u32);
        let n = (self.w * self.h) as usize;
        for i in 0..n {
            unsafe { *self.bits.add(i) = v }
        }
    }

    /// Vertical run with a fractional top edge - one column of settled snow.
    pub fn column(&self, x: i32, top: f32, bottom: f32, c: Rgb, a: f32) {
        if bottom <= top {
            return;
        }
        let first = top.floor();
        self.plot(x, first as i32, c, a * (1.0 - (top - first)));
        let mut y = first as i32 + 1;
        while (y as f32) < bottom {
            self.plot(x, y, c, a);
            y += 1;
        }
    }

    pub unsafe fn present(&self, hwnd: HWND, ox: i32, oy: i32) {
        let screen = GetDC(null_mut());
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let dst = POINT { x: ox, y: oy };
        let size = SIZE {
            cx: self.w,
            cy: self.h,
        };
        let src = POINT { x: 0, y: 0 };
        UpdateLayeredWindow(
            hwnd,
            screen,
            &dst,
            &size,
            self.hdc,
            &src,
            0 as COLORREF,
            &blend,
            ULW_ALPHA,
        );
        ReleaseDC(null_mut(), screen);
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.hdc);
            DeleteObject(self.hbmp as HGDIOBJ);
        }
    }
}
