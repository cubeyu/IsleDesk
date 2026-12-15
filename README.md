<p align="center">
  <img src="design/icons/app-icon-color.svg" width="96" alt="IsleDesk icon: a teal island under an orange sun arc on deep indigo">
</p>

<h1 align="center">IsleDesk</h1>

<h3 align="center">The light outside decides the light inside.</h3>

<p align="center">A Windows appearance kernel. It reads the sun's elevation for your coordinates, turns it into one number between 0 and 1, and every surface it will ever draw — Dock, top bar, desktop island — reads that same number.<br>Not a theme switch. A continuous state that the whole desktop shares.</p>

<p align="center">
  <a href="#install"><strong>Install IsleDesk →</strong></a>　·　
  <a href="#what-this-is">What this is</a>　·　
  <a href="#why-it-exists">Why it exists</a>　·　
  <a href="#what-works-today">What works</a>　·　
  <a href="#what-does-not-work-yet">What does not</a>　·　
  <a href="#roadmap">Roadmap</a>　·　
  <a href="README.zh-CN.md">中文</a>
</p>

<p align="center"><sub>Alpha v0.0.3 · Windows 10 / 11 · x64 · Rust + Win32 · no Electron, no WebView in the kernel · MIT</sub></p>

## What this is

IsleDesk is being built as four layers. The first two have something you can run; the other two have designs, gates and a repository, but no code that talks to each other yet. The table is the honest version.

| Layer | What it is | Where it is |
| --- | --- | --- |
| Kernel | `isled.exe`, Rust + Win32: solar elevation → luminance → a scheduling state machine → the two Windows theme values | **Works.** Schedules, debounces, survives restart, self-tests |
| Surfaces | Dock, top bar, desktop island, Stage Manager — native layered windows, no web views | **Dock works** (v0.0.3). Top bar, island and Stage Manager are still design only |
| Material system | Liquid glass / acrylic / soft-neumorphic / pixel-block, as one parameterised pipeline rather than four hand-drawn skins | Designed in `design/`; the Dock ships a first self-drawn glass pass, not the full pipeline |
| Settings | Tauri v2 app sharing the same four material presets | Mock backend in `apps/settings/`, not wired to the kernel |

In one sentence: **the brain that decides how everything should look is running, and one of the things it draws — the Dock — now exists and moves.**

## Why it exists

There is no shortage of Windows docks. MyDockFinder, several MacDock forks, and 岛仔 all draw a convincing macOS dock. What none of them do is agree with each other about appearance: each tool decides its own blur, its own tint, its own animation curve, and each re-derives light/dark separately. Install two of them and you get two desktops fighting on one screen.

So the gap is not another dock. The gap is a single source of truth.

| | A dock tool | IsleDesk |
| --- | --- | --- |
| Where appearance comes from | Its own settings page, per surface | One luminance value, shared by every surface |
| Light and dark | A boolean you flip | A continuous curve; surfaces cross-fade at 0.5 |
| Several surfaces at once | Each draws itself, they disagree | Every surface reads the same bus, so they cannot disagree |
| Who owns the screen edge | Whoever registers first | One consumer wins the AppBar arbitration, everyone else yields |
| Sun | Not modelled | Elevation and azimuth computed, driven by your coordinates |

That is the whole bet: **appearance is a continuous quantity, not a theme flag.** Once one number drives everything, adding a fifth surface costs one more subscriber, not one more design language.

## What works today

v0.0.3 is a tray application with a scheduler in it, plus a Dock that renders on a real screen: it samples and blurs the desktop behind itself, sits above an auto-hidden taskbar, and is verified by pixel diff instead of by its own status report. Everything below was run on Windows 11 before release.

| Thing | How it behaves |
| --- | --- |
| **Dock surface** | A self-drawn layered window, 334×107 DIP, bottom-centred on the primary work area. No web view, no acrylic cheat: the panel, shadow and indicators are rasterised per frame into a 32-bit DIB |
| Dock magnification | Hover an icon and it grows to 1.5× over ~180 ms on an ease-out curve; neighbours are carried along at 15% weight, so the bar breathes instead of snapping. Every icon keeps a fixed slot centre, so nothing shifts sideways and the last icon is never clipped |
| Dock items | Real taskbar-pinned apps, icon and label read from the shell (falling back to a built-in set when nothing is pinned). Left click launches or brings the app forward |
| Dock right-click | One menu on the bar: show / hide the Dock, launch any item by name, open the config folder, reload the config, quit |
| Dock indicators | A dot under the icon of every app that has a window open, tinted with the current theme accent |
| Dock hide / show | Optional auto-hide: the bar collapses to a thin sliver at the screen edge after a delay and springs back when the pointer touches that edge. `Ctrl+Alt+D` (or either menu) toggles the whole Dock |
| Dock materials | Four presets behind one rasteriser: liquid glass (default), acrylic, soft neumorph, pixel block — `[dock] material` |
| Tray icon and menu | Green rounded icon. Right-click: light / dark / follow schedule / pause scheduling / open config / reload config / toggle Dock / quit |
| Scheduled switching | Two modes. **Fixed times** (e.g. 07:00 light, 19:00 dark) or **solar** — elevation for your latitude and longitude, mapped through a curve to luminance 0..1 |
| Crossing the line | Luminance is continuous; the theme flips only when it crosses 0.5, with an 8-second debounce so a cloudy sunrise does not flap your desktop |
| Global hotkey | `Ctrl+Alt+L` toggles immediately and pins the state until the next scheduled boundary |
| Launch at login | One `HKCU\...\Run` value. Off unless you ask for it |
| Wallpaper | Basic switching included; `IDesktopWallpaper` per-monitor control is not |
| Configuration | `%APPDATA%\IsleDesk\config.toml`, sample shipped in the zip. A `[dock]` section holds `enabled`, `position`, `material`, `scale`, `auto_hide`, `magnify`, `show_indicators`, `items`, `toggle_hotkey` |
| Self-test | `isled.exe --selftest --verbose` — config round-trip, hotkey parsing, solar curve, debounce state machine, registry backup/restore, spring convergence, hit-area maths at 96/120/144/192 DPI, `[dock]` config round-trip, refresh-rate query, a real `WaitForVBlank` measurement, a real layered-window present round-trip, and tray window creation. 12 checks, exit code 0 when green |
| Diagnostics | `isled.exe --diagnose` — config path, active mode, current theme values, next switch time, whether the kernel is already running |
| Build gate | CI on `windows-latest`: fmt, clippy `-D warnings`, 115 unit tests, release build, a headless self-test that must exit 0, and a real smoke test that starts the process, holds it 8 seconds and shuts it down cleanly. Locally there is also `tools/qa/dock-smoke.ps1`: 15 checks that diff the screen against a pre-launch baseline, count icon columns in the dumped DIB, compare hover against idle by hash, and require the `[quit]` trail in `isled.log`. On a runner without an interactive desktop it prints SKIP and exits 0 rather than pretending to pass |

What it writes to your system, in full: `AppsUseLightTheme` and `SystemUsesLightTheme` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`, and the Run entry if you enable autostart. Nothing else. Rollback is in [RUNBOOK.md](RUNBOOK.md).

## What does not work yet

This is where the project actually is, written down instead of hidden.

- **No top bar.** Not the 36 DIP bar, not the menus, not the status items.
- **No desktop island.** Not the 128×48 idle pill, not the expanded 320/360 states, not the 220 ms transition.
- **No Stage Manager.** Groups, the side strip, the parked-window thumbnails — none of it.
- **The Dock is bottom-only, primary-display-only.** `position = "left"` or `"right"` falls back to `bottom` and logs `E_CONFIG_UNSUPPORTED`. Multi-monitor Docks, window parking and drag-to-reorder are not implemented.
- **Glass is approximated, not refracted.** v0.0.3 grabs the screen region behind the Dock with GDI `BitBlt`, blurs it with a two-pass separable box filter (radius ≈ 21 px at 150% DPI) and blits it through a rounded-rect coverage mask, so the panel really does show a blurred desktop. It is not wallpaper-aware refraction: Windows Graphics Capture and a real material pipeline remain the plan (§6.8.7).
- **No material system in code.** The liquid-glass stack (eight layers, ink at 42% on dark ground) exists as design tokens and HTML, not as a compositor pipeline.
- **No title-bar fusion.** The three-tier plan (A: `DwmSetWindowAttribute` tinting, B: self-drawn, C: overlay proxy with `hit_rects` forwarding) is designed and documented; none of the tiers is implemented.
- **No settings app.** There is an eleven-page clickable prototype with a mock backend; it does not talk to the kernel.
- **No automatic location.** You type latitude and longitude. The Windows location API is not wired.
- **112 open questions in the docs.** The development document carries 112 `TODO(待验证)` markers because the reference repositories were analysed on a different machine. Performance numbers in it are design targets, not measurements.
- **No auto-update.** New versions come from Releases.

## Install

Download `IsleDesk-v0.0.3-windows-x64.zip` from [Releases](https://github.com/cubeyu/IsleDesk/releases), unzip anywhere, double-click `isled.exe`.

```
https://github.com/cubeyu/IsleDesk/releases/download/v0.0.3/IsleDesk-v0.0.3-windows-x64.zip
```

If `github.com` is unreachable on your network, prefix the same URL with a mirror such as `https://gh-proxy.com/`.

A green tray icon means it started, and the Dock appears at the bottom of your primary screen. No window opens — it is a tray application. To stop it: tray → quit, or `isled.exe --quit`.

Check it before trusting it:

```powershell
isled.exe --selftest --verbose
isled.exe --diagnose
```

Exit codes: `0` fine, `1` self-test failed, `2` bad arguments, `3` already running, `4` runtime error.

Install, rollback and a symptom → cause → fix table are in [RUNBOOK.md](RUNBOOK.md).

## Roadmap

The development document fixes the milestone order; the week counts assume one person plus agents. No release dates are promised here.

| Milestone | Content | Weeks |
| --- | --- | --- |
| P0 | Kernel, tray, scheduling, CI (shipped as v0.0.1) | done |
| P1 | Appearance bus + material pipeline as a library | 3 |
| P2 | Dock: magnification, running indicators, window parking (magnification + indicators shipped as v0.0.2; parking and drag-to-reorder remain) | 4 |
| P3 | Top bar: menus, status items, calendar surface | 3 |
| P4a / P4b | Stage Manager: grouping and ledger / rendering and thumbnails | 3 + 3 |
| P5 | Desktop island: idle pill, expansion, multi-task state | 3 |
| P6 | Settings app on Tauri v2, four material presets | 3 |

Total 25 weeks. Two rules do not bend: the kernel and every native surface stay Rust + Win32 + DirectComposition (no web view in the compositor path), and nothing injects a DLL into another process — the title-bar work uses an overlay that forwards hit rectangles instead.

## Building

```bash
cargo test                                    # pure-logic unit tests, runs on Linux
cargo check --target x86_64-pc-windows-msvc   # Windows target compile check
```

Linking needs the MSVC toolchain **and the Windows SDK**; having Visual Studio alone is not enough (`LNK1181: cannot open kernel32.lib` is the symptom).

Without the Windows SDK, build on the GNU host instead — a portable mingw-w64 enables a full release build on a machine that has no Visual Studio at all:

```bash
cargo +stable-x86_64-pc-windows-gnu build --release --bin isled
```

`.github/workflows/ci.yml` runs three jobs: `linux-tests` (fmt, clippy, tests on the pure-logic crates), `windows-build` (fmt, clippy, tests, release build, headless self-test must exit 0, 8-second smoke test, artifact upload) and `release` (packages `IsleDesk-v<version>-windows-x64.zip` and publishes a GitHub Release on a `v*` tag).

For the Dock there is a separate on-machine gate: `pwsh -NoProfile -File tools/qa/dock-smoke.ps1` starts a real instance, dumps composited frames to BMP, measures each icon's visible width pixel by pixel and asserts the magnification is local — 16 checks, no manual clicking. It needs pwsh 7 (Windows PowerShell 5.1 misparses UTF-8 scripts without a BOM).

## Repository layout

| Path | Responsibility |
| --- | --- |
| `crates/isle-core` | Pure logic: config model, version migration, validation, path derivation, hotkey parsing |
| `crates/isle-appearance` | Pure logic: solar elevation → luminance → scheduling state machine, no Win32 |
| `crates/isle-win32` | Thin Win32 wrappers: theme registry, autostart, global hotkey, wallpaper, single-instance mutex, DIB surface presentation, shell icons / window enumeration |
| `crates/isle-selftest` | `--selftest` and `--diagnose` |
| `bins/isled` | Kernel entry point: CLI dispatch and desktop wiring, plus `dock.rs` (the Dock window) |
| `design/` | HTML prototypes and tokens for Dock, bar, island, materials, settings |
| `apps/settings/` | Settings app prototype on a mock backend |
| `docs/` | Development document (18 chapters), QA plans, index |
| `tools/` | Packaging, solar ephemeris fixture generation, QA scripts (`tools/qa/dock-smoke.ps1`) |
| `tests/` | Acceptance plan mapping and fixtures |

The development document is the reason this repository is unusually honest about itself: 18 chapters, 74 machine-checkable criteria across milestones M0–M7, and every assumption marked as verified or not.

## License

[MIT](LICENSE)