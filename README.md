# Desktop Weather

A small Windows toy in the spirit of the old desktop screen mates: pick a mood and it
plays over your desktop, click-through, while you keep working.

| Mode | What it does |
| --- | --- |
| **Rain** | Depth-sorted streaks with gusting wind. Drops splash on whatever they land on - the ground, the taskbar, the top edge of your windows. |
| **Storm** | Faster, heavier, more slanted rain, and **lightning that lights up your actual desktop**: a forked channel struck down the screen with a soft halo, one or two flickers per strike, and a white flash that brightens everything for a moment - rain included. |
| **Snow** | Drifting flakes that **settle**. Every visible window's top edge is a ledge with its own depth map, so snow piles up along window borders, slumps into drifts, and doesn't collect where another window covers it. |
| **Spring** | Blossom petals tumbling on a soft breeze, foreshortened as they turn edge-on, over a drift of sunlit motes. |
| **Summer** | Fireflies at dusk. They wander rather than fall - each steers by a slowly turning heading - and blink on their own rhythm, a sharp pulse with a long dark gap between. |
| **Autumn** | Falling leaves that **come to rest** on those same ledges, keeping the angle they landed at. Each ledge holds the last 40; older ones are pushed off. |

Intensity runs 1-5, and the control panel restyles itself around the mode you pick -
weather on the top row of the grid, seasons on the bottom.

## Just run it

Download **[desktop-weather.exe](desktop-weather.exe)** (446 KB) and double-click it.
Nothing to install: it is a single self-contained executable that imports only Windows
system DLLs - no Rust runtime, no MinGW DLLs, no Visual C++ redistributable. Windows 10
or 11, 64-bit.

Because it is not code-signed, SmartScreen will show "Windows protected your PC" the
first time - *More info* then *Run anyway*, or build it yourself below.

Close the window to stop everything; it leaves nothing behind.

## Building from source

### 1. Install Rust

Get `rustup`, which installs the compiler and Cargo:

```bash
winget install Rustlang.Rustup
```

Or download the installer from <https://rustup.rs>. Restart your terminal afterwards so
`cargo` is on your PATH.

### 2. Give the linker something to work with

Rust does not ship a linker on Windows, so pick one of these:

**MSVC (the default toolchain).** Install the Visual Studio Build Tools with the
"Desktop development with C++" workload - several GB, but it is what `rustup` expects:

```bash
winget install Microsoft.VisualStudio.2022.BuildTools
```

**MinGW (smaller, no Visual Studio).** Install a GCC toolchain and tell rustup to use
the GNU target:

```bash
winget install BrechtSanders.WinLibs.POSIX.MSVCRT
```

```bash
rustup default stable-x86_64-pc-windows-gnu
```

winget does not put that GCC on your PATH, so copy `.cargo/config.toml.example` to
`.cargo/config.toml` and point `linker` at your own `gcc.exe` (it lands under
`%LOCALAPPDATA%\Microsoft\WinGet\Packages\BrechtSanders.WinLibs...\mingw64\bin`).

### 3. Build

```bash
cargo run --release
```

The release build matters - debug renders the same but pushes pixels far more slowly.

The app icon is embedded by `build.rs` using `windres`, which comes with the MinGW
toolchain above. On a pure MSVC setup `windres` is absent, so the build prints a warning
and produces a working executable with the default icon; everything else is identical.

## Staying out of the way

Measured on this machine (8 logical cores, 1920x1080, every mode at intensity **5/5**,
while the desktop was in normal use):

| State | CPU | RAM |
| --- | --- | --- |
| Stopped | 0.0% | ~11 MB |
| Rain / Snow / Spring / Summer / Autumn | 8-16% of one core (1.0-2.0% of total CPU) | ~27 MB |
| Storm (the expensive one - full-screen flashes) | ~23% of one core (2.8% of total) | ~27 MB |
| Fullscreen app in front | 0.00% | 27 MB |

The spread within a mode comes from the pacer: an idle machine earns 60 fps, a busy one
settles at 30. Under the load these numbers were taken at, all five modes sat at 30 fps
with 7-14 ms frames.

Four things keep it there:

- **Below-normal process priority.** Decoration should never outrank real work, so the
  scheduler hands frames whatever is left after the foreground app.
- **Adaptive frame pacing.** Frames are timed; when one costs more than 7 ms the
  simulation drops from 60 to 30 fps, and it climbs back when frames get cheap again.
  Because that measurement is wall time, it also backs off when the *machine* is busy,
  not only when the scene is heavy. The panel shows the current ms/frame and fps.
- **Pausing for fullscreen apps.** When a real fullscreen app takes the foreground the
  overlay hides itself and the timer drops to a 500 ms poll - zero measurable CPU until
  you come back.
- **Cheap big fills.** The two screen-scale effects are written for it. Soft glows
  rasterise in 2x2 blocks with a squared falloff - no per-pixel `sqrt`, a quarter of the
  writes. The lightning flash is painted onto the *freshly cleared* surface, so it is a
  plain store per pixel instead of a read-modify-write with four saturating adds; since
  additive blending doesn't care about order, the rain simply goes down on top. That one
  change took storm from ~34% of a core to ~23%.
- **Faint streak samples skip antialiasing.** Below 0.22 alpha a streak plots one pixel
  instead of two - invisible at that brightness, and streaks are the hot loop.

The RAM is dominated by two DIBs: the overlay is a 32-bit buffer the size of your
virtual desktop (8.3 MB at 1080p), which is why stopping the weather frees ~16 MB.

## Ledges: how settling decides where things land

`surfaces.rs` rescans the window list three times a second and hands `scene.rs` a
z-ordered list of frames. Deciding what counts as a surface is most of the work:

- **Extended frame bounds**, not `GetWindowRect`, so the snow line matches the border
  you actually see rather than the invisible resize margin.
- **Click-through windows are skipped.** Anything with `WS_EX_TRANSPARENT` is somebody's
  overlay - our own included - and must neither collect snow nor mask the ledges below.
- **Cloaked and faded windows are skipped**: DWM-cloaked UWP leftovers, and layered
  windows sitting below 10% opacity.
- **Shell scaffolding is skipped**: the desktop hosts (`Progman`, `WorkerW`), shadows,
  tooltips and IME helpers, all of which would otherwise be phantom full-width ledges.
- **Occlusion clipping.** A ledge's span is cut against every window in front of it, so
  a covered stretch collects nothing. If less than 6 px survives, the ledge is dropped.
- **The taskbar is just a window.** Its top edge is a ledge like any other, and because
  it is in front it masks the floor behind it.
- **The ground is per monitor.** Each display's bottom line gets its own ledge, so on a
  multi-monitor desktop snow settles at the bottom of every screen rather than only at
  the bottom of the bounding box.
- **Maximised windows have no ledge**: their top edge is off-screen, so weather falls
  past them instead of piling on an invisible line at y=0.

Whatever has settled is keyed by window handle, so a cap rides along when you drag the
window; narrow the window and the part that no longer fits falls off. Snow additionally
runs an angle-of-repose pass every frame - tall columns slump into their neighbours, so
banks look like drifts instead of spikes.

## Layout

| File | Role |
| --- | --- |
| `desktop-weather.exe` | The prebuilt release binary offered above. Refresh it with `cargo build --release` and copy `target/release/desktop-weather.exe` over it |
| `src/main.rs` | App state, both window procedures, frame pacing, fullscreen pause |
| `src/canvas.rs` | The overlay's DIB and its primitives (streaks, dots, ellipses, glows, columns) |
| `src/scene.rs` | The five simulations, ledge bookkeeping, all particle drawing |
| `src/surfaces.rs` | Window and monitor enumeration for ledges |
| `src/ui.rs` | The control panel: layout, hit-testing and a small antialiased renderer |
| `build.rs` | Compiles `assets/app.rc` (icon + version info) with windres |
| `assets/make-icon.ps1` | Regenerates `assets/icon.ico` (9 sizes, 16-256 px) |

**The overlay** is a `WS_EX_LAYERED` window spanning the whole virtual desktop. Each
frame the scene draws into a 32-bit top-down DIB handed to `UpdateLayeredWindow` with
`ULW_ALPHA`. Pixels are premultiplied (`b*a, g*a, r*a, a`) because that is what
`ULW_ALPHA` expects, and blend additively so crossing streaks and overlapping embers
brighten each other. `WS_EX_TRANSPARENT` passes clicks through; `WS_EX_NOACTIVATE`
keeps it from ever taking focus.

**The control panel** uses no stock controls. Shapes are rasterised from signed-distance
fields into an offscreen DIB (antialiased at any DPI), text is drawn over them with GDI,
and the result is blitted in one `BitBlt`. The layout scales with `GetDpiForWindow` /
`WM_DPICHANGED`, and the title bar is dark via `DWMWA_USE_IMMERSIVE_DARK_MODE`.

## Notes

- The overlay is topmost, so weather falls over your windows rather than only over the
  wallpaper. Remove `WS_EX_TOPMOST` in `start()` if you'd rather it stay behind.
- Settling tracks window *frames*, not their contents: scrolling a page under a snow cap
  doesn't disturb it.
- The lightning flash is near-white on purpose. A layered window composites as
  `src + dst*(1 - alpha)`, so washing the screen with a *tinted* colour replaces part of
  the desktop with something dimmer - over light content that reads as a shadow, not a
  flash. Only something close to white brightens everything it covers.
- Fullscreen detection deliberately ignores `SHQueryUserNotificationState`'s QUNS_BUSY.
  That flag reports "a fullscreen app is running" - and our own screen-sized overlay
  qualifies, so trusting it makes the app pause itself, unpause once hiding clears the
  condition, and oscillate. Only the D3D answer is used, plus a foreground-window check
  that excludes our own windows and treats a merely *maximised* window as not
  fullscreen (otherwise an auto-hiding taskbar would make every maximised window count).
