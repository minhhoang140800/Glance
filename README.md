# Glance

A small Windows tray app: machine metrics, wireless device batteries, quick actions and region capture.

- **Panel** (`Ctrl+Shift+G` or the tray icon): CPU, memory, CPU/GPU temperature with level meters (amber above 90% load or from 80 °C, red at 100% load), device batteries, action buttons.
- **Compact bar**: always-on-top strip with the metrics you pick; click the logo to open the panel. Hides when an app is full screen.
- **Device batteries**: mice, keyboards, headsets and controllers through the BatteryHub drivers. Low-battery notice per device, the chosen device's percentage in the tray. Click a device name in Settings › Devices to rename it.
- **Mouse** (Settings › Devices: one tab per device; battery options, then the mouse's profiles and a button map where each button gets a command, a key or a recorded macro): Logitech G mice over HID++ (tested: G304) and VXE / ATK R1 mice (CompX). Four profiles per mouse: DPI stages and default stage, polling rate, and on VXE lift-off, debounce, motion sync, angle snapping, ripple control, sleep time, sensor mode and stage colours. Profiles 2-4 switch on when a listed app comes to the front; while a screenshot is taken profile 1 is used, then the app's profile and DPI stage come back. Middle / back / forward buttons (and the DPI button of Logitech G mice: a single key is stored in the mouse, anything else is sent as F13 and played by Glance) take macros: `Ctrl+C`, `Enter, P`, `100ms`, `"text"`, `Click`, `Capture`, optionally repeated while held. The mouse is found the same on its receiver or its charging cable. While G HUB or the vendor app runs, Glance only reads (quit it to let Glance set the mouse). `glance.exe --mouse-diag <file>` dumps what Glance sees.
- **Keyboards** (Settings › Devices): Akko on RoYuan firmware (tested: 3098B) - lighting effect, brightness, speed, colour; per-key colours painted on a drawing of the board; key map (base and Fn layers: any key or combination with one modifier, media keys, off), with a backup of the original layers in %APPDATA%\Glancekko-backup. Reports are paced (the keyboard's settings channel stalls when they come too fast).
  Leobog Hi75C Pro on its cable (258A:010C) - key map of the base and Fn layers (same editor; lighting stays in LEOBOG ONE). Close LEOBOG ONE while editing: it writes its own copy of the key map.
- **Actions**: open an app or folder, mute, play/pause, next track, capture, scan QR (drag over a QR code, its content is copied), and snippets (click to copy a text or an image).
- **Capture region** (`Print Screen`): select, resize, pen, line, arrow, rectangle, text, redact (solid black, burned into the pixels), undo. `Ctrl+C` copy, `Ctrl+S` save PNG, `Esc` close (also before anything is selected). When the region holds a QR code, a QR button appears left of Copy (`Q`) and copies its content. Copy text (`O`, between Save and Close) reads Vietnamese and English text in the region with Tesseract OCR (bundled, runs only while reading).
- **Updates**: Settings › About & updates › Check for updates / Update now (GitHub Releases). When the OCR files, the sensor driver and the setup script are unchanged since the installed version (`base.id`), only the compressed `glance.exe.lzms` (about 1.3 MB) is downloaded; otherwise the full setup.

## Install

Download `Glance-Setup-<version>.exe` from [Releases](https://github.com/minhhoang140800/Glance/releases) and run it once.
The installer asks for administrator rights one time: it installs the PawnIO sensor driver (CPU temperature) and registers
two scheduled tasks, so Glance starts at sign-in and from the Start menu elevated, without UAC prompts afterwards.
Settings live in `%APPDATA%\Glance` and survive updates.

The setup file is not code-signed yet, so Windows SmartScreen may show "Windows protected your PC" on the first download:
choose **More info › Run anyway**.

## Build

Windows x64, Git Bash, Rust GNU, WinLibs MinGW-w64 (MSVCRT) and Inno Setup 6. See [ARCHITECTURE.md](ARCHITECTURE.md).

```bash
source scripts/env.sh
bash scripts/fetch-redist.sh          # PawnIO setup + modules, SHA-256 checked
python scripts/fetch-ocr.py           # Tesseract + vie/eng data (MSYS2 packages), SHA-256 checked
cargo test --workspace
bash scripts/build-installer.sh       # dist/Glance-Setup-<version>.exe + .sha256
```

Release: bump `version` in `Cargo.toml`, commit, push a tag `v<version>`. The GitHub workflow builds and attaches the setup.

## License

GPL-3.0-or-later. Battery drivers from [BatteryHub](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor) (GPL-3.0),
CPU temperature through [PawnIO](https://github.com/namazso/PawnIO) (driver installed by its official setup; modules LGPL-2.1).
