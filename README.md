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

<p align="center"><sub>Alpha v0.0.1 · Windows 10 / 11 · x64 · Rust + Win32 · no Electron, no WebView in the kernel · MIT</sub></p>

## What this is

IsleDesk is being built as four layers. Only the first one ships today; the other three have designs, gates and a repository, but no code you can run yet. The table is the honest version.

| Layer | What it is | Where it is |
| --- | --- | --- |
| Kernel | `isled.exe`, Rust + Win32: solar elevation → luminance → a scheduling state machine → the two Windows theme values | **Works.** Schedules, debounces, survives restart, self-tests |
| Material system | Liquid glass / acrylic / soft-neumorphic / pixel-block, as one parameterised pipeline rather than four hand-drawn skins | Designed in `design/`, not implemented in the kernel |
| Surfaces | Dock, top bar, desktop island, Stage Manager — native layered windows, no web views | Designed in `design/`, not implemented |
| Settings | Tauri v2 app sharing the same four material presets | Mock backend in `apps/settings/`, not wired to the kernel |

In one sentence: **the brain that decides how everything should look is running; the things it is supposed to make look good do not exist yet.**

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

v0.0.1 is a tray application with a scheduler in it. Everything below was run on Windows 11 before release.

| Thing | How it behaves |
| --- | --- |
| Tray icon and menu | Green rounded icon. Right-click: light / dark / follow schedule / pause scheduling / open config / reload config / quit |
| Scheduled switching | Two modes. **Fixed times** (e.g. 07:00 light, 19:00 dark) or **solar** — elevation for your latitude and longitude, mapped through a curve to luminance 0..1 |
| Crossing the line | Luminance is continuous; the theme flips only when it crosses 0.5, with an 8-second debounce so a cloudy sunrise does not flap your desktop |
| Global hotkey | `Ctrl+Alt+L` toggles immediately and pins the state until the next scheduled boundary |
| Launch at login | One `HKCU\...\Run` value. Off unless you ask for it |
| Wallpaper | Basic switching included; `IDesktopWallpaper` per-monitor control is not |
| Configuration | `%APPDATA%\IsleDesk\config.toml`, sample shipped in the zip |
| Self-test | `isled.exe --selftest --verbose` — config round-trip, hotkey parsing, solar curve, debounce state machine, registry backup/restore. 5 checks, exit code 0 when green |
| Diagnostics | `isled.exe --diagnose` — config path, active mode, current theme values, next switch time, whether the kernel is already running |
| Build gate | CI on `windows-latest`: fmt, clippy `-D warnings`, tests, release build, a headless self-test that must exit 0, and a real smoke test that starts the process, holds it 8 seconds and shuts it down cleanly |

What it writes to your system, in full: `AppsUseLightTheme` and `SystemUsesLightTheme` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`, and the Run entry if you enable autostart. Nothing else. Rollback is in [RUNBOOK.md](RUNBOOK.md).

## What does not work yet

This is where the project actually is, written down instead of hidden.

- **No Dock.** No magnification, no running indicators, no window parking. Nothing dock-shaped exists in the shipped binary.
- **No top bar.** Not the 36 DIP bar, not the menus, not the status items.
- **No desktop island.** Not the 128×48 idle pill, not the expanded 320/360 states, not the 220 ms transition.
- **No Stage Manager.** Groups, the side strip, the parked-window thumbnails — none of it.
- **No material system in code.** The liquid-glass stack (eight layers, ink at 42% on dark ground) exists as design tokens and HTML, not as a compositor pipeline.
- **No title-bar fusion.** The three-tier plan (A: `DwmSetWindowAttribute` tinting, B: self-drawn, C: overlay proxy with `hit_rects` forwarding) is designed and documented; none of the tiers is implemented.
- **No settings app.** There is an eleven-page clickable prototype with a mock backend; it does not talk to the kernel.
- **No automatic location.** You type latitude and longitude. The Windows location API is not wired.
- **112 open questions in the docs.** The development document carries 112 `TODO(待验证)` markers because the reference repositories were analysed on a different machine. Performance numbers in it are design targets, not measurements.
- **No auto-update.** New versions come from Releases.

## Install

Download `IsleDesk-v0.0.1-windows-x64.zip` from [Releases](https://github.com/cubeyu/IsleDesk/releases), unzip anywhere, double-click `isled.exe`.

```
https://github.com/cubeyu/IsleDesk/releases/download/v0.0.1/IsleDesk-v0.0.1-windows-x64.zip
```

If `github.com` is unreachable on your network, prefix the same URL with a mirror such as `https://gh-proxy.com/`.

A green tray icon means it started. No window opens — it is a tray application. To stop it: tray → quit, or `isled.exe --quit`.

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
| P2 | Dock: magnification, running indicators, window parking | 4 |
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

`.github/workflows/ci.yml` runs three jobs: `linux-tests` (fmt, clippy, tests on the pure-logic crates), `windows-build` (fmt, clippy, tests, release build, headless self-test must exit 0, 8-second smoke test, artifact upload) and `release` (packages `IsleDesk-v<version>-windows-x64.zip` and publishes a GitHub Release on a `v*` tag).

## Repository layout

| Path | Responsibility |
| --- | --- |
| `crates/isle-core` | Pure logic: config model, version migration, validation, path derivation, hotkey parsing |
| `crates/isle-appearance` | Pure logic: solar elevation → luminance → scheduling state machine, no Win32 |
| `crates/isle-win32` | Thin Win32 wrappers: theme registry, autostart, global hotkey, wallpaper, single-instance mutex |
| `crates/isle-selftest` | `--selftest` and `--diagnose` |
| `bins/isled` | Kernel entry point: CLI dispatch and desktop wiring |
| `design/` | HTML prototypes and tokens for Dock, bar, island, materials, settings |
| `apps/settings/` | Settings app prototype on a mock backend |
| `docs/` | Development document (18 chapters), QA plans, index |
| `tools/` | Packaging, solar ephemeris fixture generation, QA scripts |
| `tests/` | Acceptance plan mapping and fixtures |

The development document is the reason this repository is unusually honest about itself: 18 chapters, 74 machine-checkable criteria across milestones M0–M7, and every assumption marked as verified or not.

## License

[MIT](LICENSE)