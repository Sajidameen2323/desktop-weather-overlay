//! The five weather simulations and everything they draw.
//!
//! * **Rain** - depth-sorted streaks with gusting wind; drops splash on whatever
//!   surface they land on, including the top edge of your windows.
//! * **Snow** - drifting flakes that *settle*: every window's top edge is a ledge with
//!   a per-column depth map, so snow piles up along window borders and slumps into
//!   drifts. Stretches hidden behind other windows don't collect.
//! * **Spring** - blossom petals tumbling on a soft breeze, with sunlit motes.
//! * **Autumn** - falling leaves that come to rest along window borders and the
//!   ground, keeping the angle they landed at.
//! * **Volcano** - a vent at the bottom edge throwing glowing embers on ballistic
//!   arcs, with bursts, trails and a haze of falling ash.

use crate::canvas::{Canvas, Rgb};
use crate::surfaces::{self, WinRect};

pub const MIN_LEVEL: i32 = 1;
pub const MAX_LEVEL: i32 = 5;

const MAX_SNOW: f32 = 15.0;
const SNOW_PER_FLAKE: f32 = 1.8;
/// How steep a snow bank may get before it slumps sideways.
const SNOW_SLOPE: f32 = 0.9;
/// Leaves kept on any one ledge; the oldest is pushed off when a new one lands.
const MAX_RESTING: usize = 40;
/// Ledges narrower than this after occlusion aren't worth tracking.
const MIN_LEDGE_SPAN: i32 = 6;

const RAIN_COLOR: Rgb = [175.0, 205.0, 255.0];
const SNOW_COLOR: Rgb = [232.0, 241.0, 255.0];
const MOTE_COLOR: Rgb = [255.0, 244.0, 206.0];
const FIREFLY_CORE: Rgb = [225.0, 255.0, 170.0];
const FIREFLY_GLOW: Rgb = [150.0, 255.0, 90.0];
const BOLT_CORE: Rgb = [255.0, 253.0, 245.0];
const BOLT_HALO: Rgb = [130.0, 168.0, 255.0];
/// Near-white on purpose. A layered window composites as `src + dst*(1 - alpha)`, so a
/// *tinted* wash replaces part of the desktop with a dimmer colour and reads as a
/// shadow over light content; only something close to white brightens everything.
const FLASH_COLOR: Rgb = [250.0, 252.0, 255.0];

const PETAL_TINTS: [Rgb; 4] = [
    [255.0, 196.0, 220.0],
    [255.0, 224.0, 236.0],
    [252.0, 242.0, 246.0],
    [255.0, 172.0, 202.0],
];
const LEAF_TINTS: [Rgb; 5] = [
    [232.0, 150.0, 58.0],
    [212.0, 92.0, 42.0],
    [176.0, 58.0, 40.0],
    [238.0, 190.0, 72.0],
    [152.0, 98.0, 48.0],
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Rain,
    Storm,
    Snow,
    Spring,
    Summer,
    Autumn,
}

impl Mode {
    /// Weather on the top row, seasons on the bottom.
    pub const ALL: [Mode; 6] = [
        Mode::Rain,
        Mode::Storm,
        Mode::Snow,
        Mode::Spring,
        Mode::Summer,
        Mode::Autumn,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Rain => "Rain",
            Mode::Storm => "Storm",
            Mode::Snow => "Snow",
            Mode::Spring => "Spring",
            Mode::Summer => "Summer",
            Mode::Autumn => "Autumn",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Mode::Rain => "Splashes",
            Mode::Storm => "Lightning",
            Mode::Snow => "It settles",
            Mode::Spring => "Blossom",
            Mode::Summer => "Fireflies",
            Mode::Autumn => "Leaves rest",
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            Mode::Rain | Mode::Storm => "drops",
            Mode::Snow => "flakes",
            Mode::Spring => "petals",
            Mode::Summer => "fireflies",
            Mode::Autumn => "leaves",
        }
    }

    pub fn accent(self) -> [u8; 3] {
        match self {
            Mode::Rain => [88, 166, 255],
            Mode::Storm => [150, 172, 255],
            Mode::Snow => [198, 222, 255],
            Mode::Spring => [255, 150, 194],
            Mode::Summer => [214, 240, 120],
            Mode::Autumn => [240, 150, 60],
        }
    }
}

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed | 1)
    }
    fn next_u32(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 32) as u32
    }
    fn frand(&mut self) -> f32 {
        self.next_u32() as f32 / u32::MAX as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + self.frand() * (hi - lo)
    }
    fn pick<const N: usize>(&mut self, from: &[Rgb; N]) -> Rgb {
        from[(self.next_u32() as usize) % N]
    }
}

#[derive(Clone, Copy)]
struct P {
    x: f32,
    y: f32,
    px: f32,
    py: f32,
    vy: f32,
    /// 0.0 = far away (small, slow, faint), 1.0 = right in front of you.
    d: f32,
    phase: f32,
    angle: f32,
    spin: f32,
    tint: Rgb,
}

struct Splash {
    x: f32,
    y: f32,
    r: f32,
    life: f32,
}

/// A leaf that has come to rest on a ledge, positioned relative to the ledge's left
/// edge so it travels with the window.
#[derive(Clone, Copy)]
struct Rest {
    rel_x: f32,
    rx: f32,
    angle: f32,
    tint: Rgb,
}

/// A horizontal surface things can settle on: a window's top edge, or a monitor floor.
struct Ledge {
    /// Window handle, or a negative synthetic id for a monitor's ground line.
    id: isize,
    y: i32,
    x0: i32,
    x1: i32,
    /// Snow height per pixel column, indexed from `x0`.
    depth: Vec<f32>,
    resting: Vec<Rest>,
    /// Stretches of the ledge that aren't hidden behind a window in front of it.
    segs: Vec<(i32, i32)>,
}

impl Ledge {
    fn visible_at(&self, x: i32) -> bool {
        self.segs.iter().any(|&(a, b)| x >= a && x < b)
    }

    fn add_snow(&mut self, col: i32, amount: f32) {
        let n = self.depth.len() as i32;
        for (off, share) in [(0, 1.0), (-1, 0.5), (1, 0.5), (-2, 0.2), (2, 0.2)] {
            let i = col + off;
            if i >= 0 && i < n {
                self.depth[i as usize] = (self.depth[i as usize] + amount * share).min(MAX_SNOW);
            }
        }
    }

    /// Angle-of-repose pass: tall columns slump into their shorter neighbours, which
    /// turns a row of spikes into believable drifts.
    fn settle(&mut self) {
        let n = self.depth.len();
        if n < 3 {
            return;
        }
        for i in 1..n - 1 {
            let d = self.depth[i];
            let left = self.depth[i - 1];
            let right = self.depth[i + 1];
            if d - left > SNOW_SLOPE {
                let t = (d - left) * 0.28;
                self.depth[i] -= t;
                self.depth[i - 1] += t;
            }
            if d - right > SNOW_SLOPE {
                let t = (d - right) * 0.28;
                self.depth[i] -= t;
                self.depth[i + 1] += t;
            }
        }
    }

    fn snow_columns(&self) -> usize {
        self.depth.iter().filter(|&&d| d >= 0.35).count()
    }
}

pub struct Scene {
    pub w: i32,
    pub h: i32,
    pub mode: Mode,
    pub level: i32,
    parts: Vec<P>,
    extra: Vec<P>,
    splashes: Vec<Splash>,
    ledges: Vec<Ledge>,
    surface_age: f32,
    exclude: [isize; 2],
    wind: f32,
    wind_target: f32,
    wind_timer: f32,
    /// Lightning: countdown to the next strike, how lit the sky is right now, the
    /// channel geometry, and the flicker that makes one strike read as several.
    strike_timer: f32,
    flash: f32,
    bolt: Vec<(Vec<(f32, f32)>, f32)>,
    bolt_life: f32,
    flicker_timer: f32,
    flickers: i32,
    rng: Rng,
}

impl Scene {
    pub fn new(w: i32, h: i32, mode: Mode, level: i32, exclude: [isize; 2], seed: u64) -> Scene {
        let mut scene = Scene {
            w,
            h,
            mode,
            level,
            parts: Vec::new(),
            extra: Vec::new(),
            splashes: Vec::new(),
            ledges: Vec::new(),
            surface_age: 0.0,
            exclude,
            wind: 0.0,
            wind_target: 0.0,
            wind_timer: 0.0,
            strike_timer: 1.2,
            flash: 0.0,
            bolt: Vec::new(),
            bolt_life: 0.0,
            flicker_timer: 0.0,
            flickers: 0,
            rng: Rng::new(seed),
        };
        scene.populate(true);
        scene
    }

    pub fn set_mode(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.parts.clear();
        self.extra.clear();
        self.splashes.clear();
        self.bolt.clear();
        self.bolt_life = 0.0;
        self.flash = 0.0;
        self.strike_timer = 1.2;
        for l in self.ledges.iter_mut() {
            l.depth.iter_mut().for_each(|d| *d = 0.0);
            l.resting.clear();
        }
        self.populate(true);
    }

    pub fn set_level(&mut self, level: i32) {
        self.level = level.clamp(MIN_LEVEL, MAX_LEVEL);
        self.populate(false);
    }

    pub fn particles(&self) -> usize {
        self.parts.len() + self.extra.len()
    }

    pub fn ledges(&self) -> usize {
        self.ledges.len()
    }

    /// Resting leaves, plus snow-bearing columns - i.e. how much has stuck.
    pub fn settled(&self) -> usize {
        self.ledges
            .iter()
            .map(|l| l.resting.len() + l.snow_columns())
            .sum()
    }

    /// Falling particles for the current mode and intensity.
    fn target_count(&self) -> usize {
        let area = self.w as f32 * self.h as f32;
        let scale = self.level as f32 / 3.0;
        let per = match self.mode {
            Mode::Rain => 2600.0,
            Mode::Storm => 2500.0, // the drama comes from speed and lightning, not count
            Mode::Snow => 4200.0,
            Mode::Spring => 9000.0,
            Mode::Summer => 17000.0, // a meadow at dusk, not a swarm
            Mode::Autumn => 14000.0,
        };
        (area / per * scale) as usize
    }

    fn populate(&mut self, scatter: bool) {
        let want = self.target_count().max(16);
        let (w, h) = (self.w as f32, self.h as f32);
        let mode = self.mode;

        {
            let Scene {
                parts, extra: _, rng, ..
            } = self;
            parts.truncate(want);
            while parts.len() < want {
                let mut p = match mode {
                    Mode::Rain => spawn_drop(rng, w, false),
                    Mode::Storm => spawn_drop(rng, w, true),
                    Mode::Snow => spawn_flake(rng, w),
                    Mode::Spring => spawn_petal(rng, w),
                    Mode::Summer => spawn_firefly(rng, w, h),
                    Mode::Autumn => spawn_leaf(rng, w),
                };
                // Fireflies are placed where they live already.
                if scatter && mode != Mode::Summer {
                    p.y = rng.range(0.0, h);
                    p.py = p.y;
                }
                parts.push(p);
            }
        }

        // Spring's second layer: slow sunlit motes.
        if mode == Mode::Spring {
            let motes =
                (self.w as f32 * self.h as f32 / 16000.0 * self.level as f32 / 3.0) as usize;
            self.extra.truncate(motes);
            while self.extra.len() < motes {
                let mut p = spawn_mote(&mut self.rng, w);
                if scatter {
                    p.y = self.rng.range(0.0, h);
                }
                self.extra.push(p);
            }
        } else {
            self.extra.clear();
        }
    }

    // -- ledges ------------------------------------------------------------

    /// Rebuild the ledge list from the current window layout, carrying anything
    /// already settled over so a window keeps its cap while you move it.
    fn refresh_surfaces(&mut self, origin: (i32, i32)) {
        let rects = unsafe { surfaces::scan(self.exclude, origin, (self.w, self.h)) };
        let mut fresh: Vec<Ledge> = Vec::with_capacity(rects.len() + 2);

        for (i, r) in rects.iter().enumerate() {
            // A ledge needs to be on screen, and a maximised window whose top edge is
            // off the top has no visible border to collect anything.
            if r.y0 <= 0 || r.y0 >= self.h {
                continue;
            }
            let span = (r.x0.max(0), r.x1.min(self.w));
            if span.1 - span.0 < MIN_LEDGE_SPAN {
                continue;
            }
            let segs = clip_against(span, &rects[..i], r.y0);
            if visible_width(&segs) < MIN_LEDGE_SPAN {
                continue;
            }
            fresh.push(new_ledge(r.hwnd, r.y0, span, segs));
        }

        // The ground: the bottom line of every monitor, minus whatever stands on it.
        // (The taskbar is a normal window here, so its own top edge is a ledge and it
        // masks the floor behind it.)
        let monitors = unsafe { surfaces::monitors(origin) };
        for (i, &(mx0, _, mx1, my1)) in monitors.iter().enumerate() {
            let y = (my1 - 1).clamp(0, self.h - 1);
            let span = (mx0.max(0), mx1.min(self.w));
            if span.1 - span.0 < MIN_LEDGE_SPAN {
                continue;
            }
            let segs = clip_against(span, &rects, y);
            if visible_width(&segs) < MIN_LEDGE_SPAN {
                continue;
            }
            fresh.push(new_ledge(-(i as isize + 1), y, span, segs));
        }

        for l in fresh.iter_mut() {
            if let Some(old) = self.ledges.iter().find(|o| o.id == l.id) {
                let n = l.depth.len().min(old.depth.len());
                l.depth[..n].copy_from_slice(&old.depth[..n]);
                // Anything that no longer fits (the window was narrowed) falls off.
                let span = (l.x1 - l.x0) as f32;
                l.resting.extend(
                    old.resting
                        .iter()
                        .filter(|r| r.rel_x >= 0.0 && r.rel_x < span)
                        .copied(),
                );
            }
        }
        self.ledges = fresh;
    }

    /// Topmost ledge crossed by a particle falling from `y_prev` to `y_now`.
    /// `on_snow` makes flakes land on top of snow already there.
    fn landing(&self, x: i32, y_prev: f32, y_now: f32, on_snow: bool) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for (i, l) in self.ledges.iter().enumerate() {
            if x < l.x0 || x >= l.x1 {
                continue;
            }
            let surface = if on_snow {
                l.y as f32 - l.depth[(x - l.x0) as usize]
            } else {
                l.y as f32
            };
            if y_prev <= surface
                && y_now >= surface
                && best.is_none_or(|(_, b)| surface < b)
                && l.visible_at(x)
            {
                best = Some((i, surface));
            }
        }
        best
    }

    // -- simulation --------------------------------------------------------

    pub fn step(&mut self, dt: f32, origin: (i32, i32)) {
        self.wind_timer -= dt;
        if self.wind_timer <= 0.0 {
            let reach = match self.mode {
                Mode::Snow => 90.0,
                Mode::Spring => 80.0,
                Mode::Autumn => 210.0,
                Mode::Storm => 300.0,
                Mode::Rain => 150.0,
                Mode::Summer => 30.0, // a still summer evening
            };
            self.wind_target = self.rng.range(-reach, reach);
            self.wind_timer = self.rng.range(2.5, 7.0);
        }
        self.wind += (self.wind_target - self.wind) * (dt * 0.6).min(1.0);

        // Every mode wants the window layout: settling for snow and leaves, splashes
        // for rain and storms.
        self.surface_age -= dt;
        if self.surface_age <= 0.0 {
            self.refresh_surfaces(origin);
            self.surface_age = 0.35;
        }

        match self.mode {
            Mode::Rain => self.step_rain(dt),
            Mode::Storm => {
                self.step_rain(dt);
                self.step_lightning(dt);
            }
            Mode::Snow => self.step_snow(dt),
            Mode::Spring | Mode::Autumn => self.step_drifters(dt),
            Mode::Summer => self.step_fireflies(dt),
        }
    }

    /// Fireflies wander rather than fall: each one steers by a slowly turning heading
    /// and blinks on its own rhythm.
    fn step_fireflies(&mut self, dt: f32) {
        let (w, h, wind) = (self.w as f32, self.h as f32, self.wind);
        for p in self.parts.iter_mut() {
            p.phase += dt * (0.9 + 0.7 * p.d);
            // Wander: a steady turn plus a slow sinusoidal sway, so paths curve.
            p.angle += (p.spin + (p.phase * 0.6).sin() * 1.1) * dt;
            let speed = 14.0 + 34.0 * p.d;
            p.px = p.x;
            p.py = p.y;
            p.x += (p.angle.cos() * speed + wind * 0.12) * dt;
            // Flattened vertical motion, with a touch of lift - they hover.
            p.y += (p.angle.sin() * speed * 0.55 - 4.0) * dt;

            // Drift off one edge, come back on the other.
            if p.x < -20.0 {
                p.x = w + 20.0;
            } else if p.x > w + 20.0 {
                p.x = -20.0;
            }
            if p.y < -20.0 {
                p.y = h + 20.0;
            } else if p.y > h + 20.0 {
                p.y = -20.0;
            }
        }
    }

    /// Strikes arrive on a timer, each one a bright channel plus one or two flickers,
    /// with the sky staying lit for a moment afterwards.
    fn step_lightning(&mut self, dt: f32) {
        self.flash = (self.flash - dt * 2.6).max(0.0);
        self.bolt_life = (self.bolt_life - dt).max(0.0);
        if self.bolt_life <= 0.0 {
            self.bolt.clear();
        }

        if self.flickers > 0 {
            self.flicker_timer -= dt;
            if self.flicker_timer <= 0.0 {
                self.flickers -= 1;
                self.flicker_timer = self.rng.range(0.05, 0.13);
                self.flash = self.rng.range(0.55, 0.85);
                self.bolt_life = self.rng.range(0.10, 0.20);
                // Re-strike along a slightly different channel.
                let (w, h) = (self.w as f32, self.h as f32);
                self.bolt = make_bolt(&mut self.rng, w, h);
            }
            return;
        }

        self.strike_timer -= dt;
        if self.strike_timer <= 0.0 {
            // Higher intensity means a busier storm.
            let spacing = 1.7 - 0.2 * self.level as f32;
            self.strike_timer = self.rng.range(1.8, 5.4) * spacing.max(0.5);
            let (w, h) = (self.w as f32, self.h as f32);
            self.bolt = make_bolt(&mut self.rng, w, h);
            self.bolt_life = self.rng.range(0.14, 0.26);
            self.flash = 1.0;
            self.flickers = if self.rng.frand() < 0.65 { 1 } else { 2 };
            self.flicker_timer = self.rng.range(0.06, 0.16);
        }
    }

    fn step_rain(&mut self, dt: f32) {
        let (w, h, wind) = (self.w as f32, self.h as f32, self.wind);
        let storm = self.mode == Mode::Storm;
        let mut hits: Vec<(f32, f32)> = Vec::new();

        for i in 0..self.parts.len() {
            let p = {
                let p = &mut self.parts[i];
                p.px = p.x;
                p.py = p.y;
                p.x += wind * (0.4 + p.d) * dt;
                p.y += p.vy * dt;
                *p
            };

            if let Some((_, surface)) = self.landing(p.x.round() as i32, p.py, p.y, false) {
                if p.d >= 0.45 {
                    hits.push((p.x, surface));
                }
                self.parts[i] = spawn_drop(&mut self.rng, w, storm);
            } else if p.y > h + 40.0 || p.x < -160.0 || p.x > w + 160.0 {
                self.parts[i] = spawn_drop(&mut self.rng, w, storm);
            }
        }

        for (x, y) in hits {
            if self.splashes.len() >= 400 {
                break;
            }
            self.splashes.push(Splash {
                x,
                y,
                r: 1.0,
                life: 1.0,
            });
        }
        for s in self.splashes.iter_mut() {
            s.r += 34.0 * dt;
            s.life -= 2.6 * dt;
        }
        self.splashes.retain(|s| s.life > 0.0);
    }

    fn step_snow(&mut self, dt: f32) {
        let (w, h, wind) = (self.w as f32, self.h as f32, self.wind);
        let mut landings: Vec<(usize, i32)> = Vec::new();

        for i in 0..self.parts.len() {
            let p = {
                let p = &mut self.parts[i];
                p.phase += dt * (0.6 + p.d);
                let sway = (p.phase * 1.6).sin() * (10.0 + 20.0 * p.d);
                p.px = p.x;
                p.py = p.y;
                p.x += (wind * (0.25 + 0.7 * p.d) + sway) * dt;
                p.y += p.vy * dt;
                *p
            };

            let x = p.x.round() as i32;
            if let Some((idx, _)) = self.landing(x, p.py, p.y, true) {
                landings.push((idx, x - self.ledges[idx].x0));
                self.parts[i] = spawn_flake(&mut self.rng, w);
            } else if p.y > h + 20.0 || p.x < -80.0 || p.x > w + 80.0 {
                self.parts[i] = spawn_flake(&mut self.rng, w);
            }
        }

        for (idx, col) in landings {
            self.ledges[idx].add_snow(col, SNOW_PER_FLAKE);
        }
        for l in self.ledges.iter_mut() {
            l.settle();
        }
    }

    /// Petals and leaves: same tumbling motion, different weight - and only autumn
    /// leaves come to rest.
    fn step_drifters(&mut self, dt: f32) {
        let (w, h, wind) = (self.w as f32, self.h as f32, self.wind);
        let autumn = self.mode == Mode::Autumn;
        let (sway_amp, sway_freq, wind_mul) = if autumn {
            (34.0, 1.1, 0.9)
        } else {
            (26.0, 1.5, 0.6)
        };
        let mut rests: Vec<(usize, P)> = Vec::new();

        for i in 0..self.parts.len() {
            let p = {
                let p = &mut self.parts[i];
                p.phase += dt * (1.0 + p.d * 0.8);
                p.angle += p.spin * dt;
                let sway = (p.phase * sway_freq).sin() * sway_amp * (0.5 + p.d);
                p.px = p.x;
                p.py = p.y;
                p.x += (wind * wind_mul * (0.3 + 0.7 * p.d) + sway) * dt;
                p.y += p.vy * dt;
                *p
            };

            if autumn {
                let x = p.x.round() as i32;
                if let Some((idx, _)) = self.landing(x, p.py, p.y, false) {
                    rests.push((idx, p));
                    self.parts[i] = spawn_leaf(&mut self.rng, w);
                    continue;
                }
            }
            if p.y > h + 30.0 || p.x < -90.0 || p.x > w + 90.0 {
                self.parts[i] = if autumn {
                    spawn_leaf(&mut self.rng, w)
                } else {
                    spawn_petal(&mut self.rng, w)
                };
            }
        }

        for (idx, p) in rests {
            let l = &mut self.ledges[idx];
            if l.resting.len() >= MAX_RESTING {
                l.resting.remove(0);
            }
            l.resting.push(Rest {
                rel_x: p.x - l.x0 as f32,
                rx: leaf_rx(p.d),
                // Settle flat-ish rather than frozen mid-tumble.
                angle: p.angle * 0.25,
                tint: p.tint,
            });
        }

        // Spring motes drift almost weightlessly.
        for i in 0..self.extra.len() {
            let p = {
                let p = &mut self.extra[i];
                p.phase += dt * 0.7;
                p.px = p.x;
                p.py = p.y;
                p.x += (wind * 0.3 + (p.phase).sin() * 9.0) * dt;
                p.y += p.vy * dt;
                *p
            };
            if p.y > h + 10.0 || p.y < -40.0 || p.x < -50.0 || p.x > w + 50.0 {
                self.extra[i] = spawn_mote(&mut self.rng, w);
            }
        }
    }

    // -- drawing -----------------------------------------------------------

    pub fn draw(&self, canvas: &Canvas) {
        canvas.clear();
        match self.mode {
            Mode::Rain => self.draw_rain(canvas),
            Mode::Storm => self.draw_storm(canvas),
            Mode::Snow => self.draw_snow(canvas),
            Mode::Spring => self.draw_spring(canvas),
            Mode::Summer => self.draw_summer(canvas),
            Mode::Autumn => self.draw_autumn(canvas),
        }
    }

    fn draw_summer(&self, canvas: &Canvas) {
        for p in &self.parts {
            // Fireflies pulse rather than fade: a sharp peak with a long dark gap.
            let pulse = ((p.phase * 1.7).sin() * 0.5 + 0.5).powi(4);
            let bright = 0.1 + 0.9 * pulse;
            canvas.glow(p.x, p.y, 5.0 + 8.0 * p.d, FIREFLY_GLOW, 0.30 * bright);
            canvas.dot(p.x, p.y, 0.7 + 1.1 * p.d, FIREFLY_CORE, bright * (0.5 + 0.5 * p.d));
        }
    }


    fn draw_storm(&self, canvas: &Canvas) {
        // The desktop lighting up goes down first, onto the freshly cleared surface,
        // so it costs a store per pixel instead of a blend.
        if self.flash > 0.0 {
            canvas.wash_cleared(FLASH_COLOR, self.flash * self.flash * 0.34);
        }

        // The channel, drawn as a soft halo under a hot core.
        if self.bolt_life > 0.0 {
            let a = (self.bolt_life * 6.0).min(1.0);
            // The cloud the stroke came out of lights up with it.
            if let Some((main, _)) = self.bolt.last() {
                if let Some(&(hx, hy)) = main.first() {
                    canvas.glow(hx, hy, 190.0, BOLT_HALO, a * 0.26);
                }
            }
            for (poly, width) in &self.bolt {
                for seg in poly.windows(2) {
                    let (p0, p1) = (seg[0], seg[1]);
                    canvas.thick_line(p0.0, p0.1, p1.0, p1.1, width * 4.5, BOLT_HALO, a * 0.26);
                    canvas.thick_line(p0.0, p0.1, p1.0, p1.1, *width, BOLT_CORE, a);
                }
            }
        }

        // Rain, lit by whatever the sky is doing.
        let lit = 1.0 + self.flash * 1.6;
        let wind = self.wind;
        for p in &self.parts {
            let vx = wind * (0.4 + p.d);
            let m = (vx * vx + p.vy * p.vy).sqrt().max(1.0);
            let len = 10.0 + 40.0 * p.d;
            let alpha = (0.14 + 0.46 * p.d) * lit;
            canvas.streak(
                p.x,
                p.y,
                p.x - vx / m * len,
                p.y - p.vy / m * len,
                RAIN_COLOR,
                alpha,
                0.1,
            );
        }
        for s in &self.splashes {
            let a = s.life * 0.5 * lit;
            for i in 0..=12 {
                let t = std::f32::consts::PI * (1.0 + i as f32 / 12.0);
                canvas.plot(
                    (s.x + s.r * t.cos()).round() as i32,
                    (s.y + s.r * t.sin() * 0.45).round() as i32,
                    RAIN_COLOR,
                    a,
                );
            }
        }

    }

    fn draw_rain(&self, canvas: &Canvas) {
        let wind = self.wind;
        for p in &self.parts {
            let vx = wind * (0.4 + p.d);
            let m = (vx * vx + p.vy * p.vy).sqrt().max(1.0);
            let len = 7.0 + 34.0 * p.d;
            let alpha = 0.16 + 0.5 * p.d;
            canvas.streak(
                p.x,
                p.y,
                p.x - vx / m * len,
                p.y - p.vy / m * len,
                RAIN_COLOR,
                alpha,
                0.12,
            );
        }
        for s in &self.splashes {
            let a = s.life * 0.5;
            for i in 0..=12 {
                let t = std::f32::consts::PI * (1.0 + i as f32 / 12.0);
                canvas.plot(
                    (s.x + s.r * t.cos()).round() as i32,
                    (s.y + s.r * t.sin() * 0.45).round() as i32,
                    RAIN_COLOR,
                    a,
                );
            }
        }
    }

    fn draw_snow(&self, canvas: &Canvas) {
        // Settled snow first, so flakes pass in front of it.
        for l in &self.ledges {
            for &(a, b) in &l.segs {
                for x in a..b {
                    let d = l.depth[(x - l.x0) as usize];
                    if d < 0.35 {
                        continue;
                    }
                    let top = l.y as f32 - d;
                    canvas.column(x, top, l.y as f32 + 1.0, SNOW_COLOR, 0.92);
                    canvas.plot(x, top.floor() as i32, [255.0, 255.0, 255.0], 0.35);
                }
            }
        }
        for p in &self.parts {
            canvas.dot(p.x, p.y, 0.6 + 1.5 * p.d, SNOW_COLOR, 0.35 + 0.55 * p.d);
        }
    }

    fn draw_spring(&self, canvas: &Canvas) {
        for p in &self.extra {
            canvas.dot(p.x, p.y, 0.5 + 0.6 * p.d, MOTE_COLOR, 0.18 + 0.3 * p.d);
        }
        for p in &self.parts {
            let rx = 2.0 + 2.4 * p.d;
            // Foreshortening as the petal turns edge-on sells the tumble.
            let ry = rx * (0.28 + 0.6 * (p.phase * 1.9).sin().abs());
            canvas.ellipse(p.x, p.y, rx, ry, p.angle, p.tint, 0.5 + 0.45 * p.d);
        }
    }

    fn draw_autumn(&self, canvas: &Canvas) {
        for l in &self.ledges {
            for r in &l.resting {
                let x = l.x0 as f32 + r.rel_x;
                if !l.visible_at(x as i32) {
                    continue;
                }
                canvas.ellipse(
                    x,
                    l.y as f32 - r.rx * 0.35,
                    r.rx,
                    r.rx * 0.42,
                    r.angle,
                    r.tint,
                    0.9,
                );
            }
        }
        for p in &self.parts {
            let rx = leaf_rx(p.d);
            let ry = rx * (0.24 + 0.5 * (p.phase * 1.3).sin().abs());
            canvas.ellipse(p.x, p.y, rx, ry, p.angle, p.tint, 0.6 + 0.4 * p.d);
        }
    }

}

/// A lightning channel: a jagged main stroke from the top of the screen, plus a few
/// forks peeling off it. Each entry is a polyline and the width to draw it at.
fn make_bolt(rng: &mut Rng, w: f32, h: f32) -> Vec<(Vec<(f32, f32)>, f32)> {
    let mut out = Vec::new();
    let mut main = Vec::new();
    let mut x = rng.range(w * 0.08, w * 0.92);
    let mut y = 0.0;
    // A consistent lean, so the stroke reads as one channel rather than a scribble.
    let drift = rng.range(-0.42, 0.42);
    let end = h * rng.range(0.55, 0.95);
    while y < end {
        main.push((x, y));
        let step = rng.range(18.0, 44.0);
        y += step;
        x += drift * step + rng.range(-20.0, 20.0);
    }
    main.push((x, y));

    for i in 2..main.len().saturating_sub(1) {
        if rng.frand() >= 0.2 {
            continue;
        }
        let (mut bx, mut by) = main[i];
        let mut fork = vec![(bx, by)];
        let dir = if rng.frand() < 0.5 { -1.0 } else { 1.0 };
        for _ in 0..rng.range(2.0, 6.0) as i32 {
            let step = rng.range(14.0, 32.0);
            bx += dir * step * rng.range(0.3, 0.95);
            by += step * rng.range(0.45, 1.0);
            fork.push((bx, by));
        }
        out.push((fork, 1.3));
    }

    out.push((main, 2.6));
    out
}

// -- spawning ---------------------------------------------------------------

fn base(rng: &mut Rng, x: f32, y: f32, d: f32) -> P {
    P {
        x,
        y,
        px: x,
        py: y,
        vy: 0.0,
        d,
        phase: rng.range(0.0, 6.28),
        angle: rng.range(0.0, 6.28),
        spin: 0.0,
        tint: [255.0, 255.0, 255.0],
    }
}

fn spawn_drop(rng: &mut Rng, w: f32, storm: bool) -> P {
    let d = rng.frand().powf(0.7);
    let (x, y) = (rng.range(-140.0, w + 140.0), rng.range(-260.0, -8.0));
    let mut p = base(rng, x, y, d);
    p.vy = if storm {
        700.0 + 1300.0 * d
    } else {
        520.0 + 1150.0 * d
    };
    p
}

fn spawn_flake(rng: &mut Rng, w: f32) -> P {
    let d = rng.frand().powf(0.8);
    let (x, y) = (rng.range(-60.0, w + 60.0), rng.range(-120.0, -4.0));
    let mut p = base(rng, x, y, d);
    p.vy = 26.0 + 78.0 * d;
    p
}

fn spawn_petal(rng: &mut Rng, w: f32) -> P {
    let d = rng.frand().powf(0.8);
    let (x, y) = (rng.range(-80.0, w + 80.0), rng.range(-140.0, -4.0));
    let mut p = base(rng, x, y, d);
    p.vy = 22.0 + 54.0 * d;
    p.spin = rng.range(-2.2, 2.2);
    p.tint = rng.pick(&PETAL_TINTS);
    p
}

fn spawn_leaf(rng: &mut Rng, w: f32) -> P {
    let d = rng.frand().powf(0.75);
    let (x, y) = (rng.range(-90.0, w + 90.0), rng.range(-180.0, -6.0));
    let mut p = base(rng, x, y, d);
    p.vy = 48.0 + 104.0 * d;
    p.spin = rng.range(-1.7, 1.7);
    p.tint = rng.pick(&LEAF_TINTS);
    p
}

fn spawn_firefly(rng: &mut Rng, w: f32, h: f32) -> P {
    let d = rng.frand();
    // They live in the lower two thirds, where the grass would be.
    let (x, y) = (rng.range(0.0, w), rng.range(h * 0.25, h));
    let mut p = base(rng, x, y, d);
    p.spin = rng.range(-0.7, 0.7);
    p
}

fn spawn_mote(rng: &mut Rng, w: f32) -> P {
    let d = rng.frand();
    let (x, y) = (rng.range(-40.0, w + 40.0), rng.range(-60.0, -2.0));
    let mut p = base(rng, x, y, d);
    p.vy = 8.0 + 22.0 * d;
    p
}

fn leaf_rx(d: f32) -> f32 {
    3.2 + 4.0 * d
}

// -- ledge helpers ----------------------------------------------------------

fn new_ledge(id: isize, y: i32, span: (i32, i32), segs: Vec<(i32, i32)>) -> Ledge {
    Ledge {
        id,
        y,
        x0: span.0,
        x1: span.1,
        depth: vec![0.0; (span.1 - span.0).max(1) as usize],
        resting: Vec::new(),
        segs,
    }
}

fn visible_width(segs: &[(i32, i32)]) -> i32 {
    segs.iter().map(|&(a, b)| b - a).sum()
}

/// Clip a ledge's span against every window in front of it that covers its line.
fn clip_against(span: (i32, i32), in_front: &[WinRect], y: i32) -> Vec<(i32, i32)> {
    let mut segs = vec![span];
    for occ in in_front {
        if occ.y0 <= y && occ.y1 > y {
            segs = surfaces::subtract(&segs, (occ.x0, occ.x1));
            if segs.is_empty() {
                break;
            }
        }
    }
    segs
}
