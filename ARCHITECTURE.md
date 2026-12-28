# Glance - architecture

Glance is a Windows x64 tray app (Rust, native Win32 + Direct2D) that shows machine metrics, wireless
device batteries, runs quick actions, and captures a screen region. English UI. GPL-3.0 (it compiles the
BatteryHub drivers from `third_party/batteryhub`, GPL-3.0, upstream commit in `UPSTREAM_COMMIT.txt`).

## Build
Toolchain: Rust GNU (host `x86_64-pc-windows-gnu`) + WinLibs MinGW-w64 gcc (MSVCRT) + Inno Setup 6.
```
source scripts/env.sh      # Git Bash: PATH + RUSTFLAGS (static CRT, specs fix)
cargo build -p <crate>     # or: cargo build --release
```
gcc breaks when its own install path has spaces, so WinLibs is reached through the junction
`D:\GlanceTools\mingw64`. Do not add `--target`; host == target so RUSTFLAGS also reach build scripts.

## Layout
| Path | Owner | Purpose |
|---|---|---|
| `app/` | core | the `glance.exe` binary: tray, hotkeys, panel, bar, toast, settings, config, snippets, actions |
| `crates/glance-battery` | battery | BatteryHub C++ drivers compiled by `build.rs` + C shim + Rust API |
| `crates/glance-sensors` | sensors | CPU load, memory, CPU temp (PawnIO), GPU temp (D3DKMT / NVML) |
| `crates/glance-mouse` | mouse | gaming-mouse settings over HID: `logitech.rs` (HID++ 2.0: 0x2201 DPI, 0x8060 rate, 0x8100 onboard profile), `atk.rs` (VXE / ATK CompX, 4 onboard slots); app side in `app/src/mouse.rs` (worker, per-app profile) and `app/src/macros.rs` (button macros, WH_MOUSE_LL + SendInput) |
| `crates/glance-capture` | capture | freeze screens, select region, annotate, redact, copy / save PNG |
| `crates/glance-update` | update | GitHub Releases check, download, silent install; light update (glance.exe.lzms + Glance-Update.json) when base.id matches |
| `installer/` | update | Inno Setup script (one setup .exe, admin, scheduled task at logon) |
| `.github/workflows/` | update | build on tag `v*`, attach setup, .sha256, glance.exe.lzms and Glance-Update.json to the release |
| `assets/` | logo | logo SVG, multi-size .ico, tray base icons |

Each crate's public API is the CONTRACT block in its `src/lib.rs`. Keep it stable; add, do not rename.

## Runtime model
- `glance.exe` runs elevated (needed for CPU temperature via PawnIO and for HID access parity with
  BatteryHub). The installer registers a scheduled task `Glance` (logon trigger, highest privileges), so
  autostart has no UAC prompt. Started non-elevated (Start menu), Glance runs `schtasks /run /tn Glance`
  and exits, so the user never sees UAC after install.
- Apps and folders launched from the panel are started de-elevated through the desktop shell.
- One sampler thread owns `Sensors`; one battery thread calls `glance_battery::poll()` every 60 s (and on
  resume / device change). Both publish into one shared `Snapshot`; UI windows repaint only on change.
- Config: `%APPDATA%\Glance\config.json` (schema version field). Never stored in the install dir.
