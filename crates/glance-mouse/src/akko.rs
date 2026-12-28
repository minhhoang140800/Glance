//! Akko keyboards on the RoYuan "yc500" firmware (USB 3151:4002: 3098B, MOD003): lighting, per-key
//! colours and the key map (base and Fn layers).
//! Protocol and pacing from sharkfin (dniminenn/sharkfin, GPL-3.0: docs/PROTOCOL.md,
//! app/src-tauri/src/{ops,commands,protocol/mod}.rs at 717b5fc), checked on a 3098B (id 69, firmware
//! 2.11): 64-byte feature reports, report id 0, on the keyboard collection of interface 0.
//!   GET: send [op, args.., ck7] then read the feature report back (the reply echoes op in byte 0;
//!        bulk page reads return the raw page instead). ck7 = 0xFF - sum(bytes 0..6) at byte 7.
//!   0x8F identify -> [8F, id u32 LE]; 0x80 firmware -> [80, lo, hi]; 0x85 profile -> [85, profile]
//!   0x87 / 0x07 LEDPARAM: [op, mode, speed 1..5 (1 fastest), brightness 0..4, option<<4 | flags, R, G, B, ck8]
//!        (ck8 over bytes 0..7 at byte 8). 3098B flags: 7 = rainbow, 8 = fixed colour.
//!   0x89 / 0x90 read base / Fn layer page: [op, profile, page 0..7, .., ck7] -> 64 raw bytes, 4 per slot.
//!   0x09 / 0x10 write base / Fn layer: 9 pages [op, profile, F8, 01, page, 0, 0, ck7, 56 bytes of the
//!        512-byte layer at 56 * page]; lands in flash on page 8.
//!   0x0C per-key picture: 7 pages [0C, 00, 80, 01, page, 0, 0, ck7, 56 bytes of 128 x RGB at 56 * page],
//!        then LEDPARAM mode 13 if the board is not on it.
//! The control endpoint stalls (until unplugged) when reports come too fast; flash writes need a
//! quiet time after them. Pacing follows sharkfin: 150 ms between reports, 100 ms between flash
//! pages, 2 s quiet after a flash batch, flash batches at least 10 s apart.
//! Never sent: erase / boot / calibration / reset opcodes (0xAC, 0x2C, 0x7F, 0xF8, 0x30, 0x31, 0xBA,
//! 0x1C, 0x1E, 0x02).
use crate::hid::{Coll, Dev};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct Keyboard {
    /// "akko:3098b"
    pub key: String,
    pub name: String,
    pub firmware: String,
    pub(crate) path: Vec<u16>,
    pub(crate) feat_len: u16,
    pub(crate) board: Board,
}

/// Which protocol a keyboard speaks. Leobog boards (`leobog.rs`) only take key maps from Glance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Board { Akko, Leobog }

/// Whether Glance sets this keyboard's lighting (and per-key colours).
pub fn has_lighting(k: &Keyboard) -> bool { k.board == Board::Akko }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Light {
    /// Wire mode (see `MODES`).
    pub mode: u8,
    /// 1..5, 5 = fastest.
    pub speed: u8,
    /// 0..4
    pub brightness: u8,
    pub rainbow: bool,
    /// 0xRRGGBB
    pub color: u32,
    pub(crate) option: u8,
    pub(crate) flags: u8,
}

/// Lighting modes of the yc500 family: (wire value, name). 13 is the per-key picture.
pub const MODES: [(u8, &str); 21] = [
    (1, "Static"), (2, "Breathing"), (3, "Spectrum"), (4, "Wave"), (5, "Ripple"), (6, "Star dots"), (7, "Flow"),
    (8, "Key shadow"), (9, "Layers"), (10, "Sine"), (11, "Spring"), (12, "Neon"), (13, "Per-key colours"), (14, "Radiant"),
    (15, "Loop"), (16, "Colour grid"), (17, "Snowfall"), (18, "Meteor"), (19, "Silent snow"), (23, "Train"), (24, "Endless"),
];

/// One key of a board drawing: label, slot in the key map and in the per-key picture, position and
/// size in the layout's units (a key is 40 x 40).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyPos { pub label: &'static str, pub slot: u8, pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

const fn k(label: &'static str, slot: u8, x: f32, y: f32) -> KeyPos { KeyPos { label, slot, x, y, w: 40.0, h: 40.0 } }
const fn kw(label: &'static str, slot: u8, x: f32, y: f32, w: f32, h: f32) -> KeyPos { KeyPos { label, slot, x, y, w, h } }

/// Akko 3098B, from sharkfin's layout `Local98_Akko_3098B.json` (canvas 893 x 295).
pub const LAYOUT_3098B: &[KeyPos] = &[
    k("Esc", 0, 1.0, 1.0), k("F1", 12, 93.0, 1.0), k("F2", 18, 139.0, 1.0), k("F3", 24, 185.0, 1.0), k("F4", 30, 231.0, 1.0),
    k("F5", 36, 300.0, 1.0), k("F6", 42, 346.0, 1.0), k("F7", 48, 392.0, 1.0), k("F8", 54, 438.0, 1.0), k("F9", 60, 507.0, 1.0),
    k("F10", 66, 553.0, 1.0), k("F11", 72, 599.0, 1.0), k("F12", 78, 645.0, 1.0), k("Del", 84, 714.0, 1.0), k("Ins", 90, 760.0, 1.0),
    k("PgUp", 96, 806.0, 1.0), k("PgDn", 102, 852.0, 1.0),
    k("`", 1, 1.0, 58.5), k("1", 7, 47.0, 58.5), k("2", 13, 93.0, 58.5), k("3", 19, 139.0, 58.5), k("4", 25, 185.0, 58.5),
    k("5", 31, 231.0, 58.5), k("6", 37, 277.0, 58.5), k("7", 43, 323.0, 58.5), k("8", 49, 369.0, 58.5), k("9", 55, 415.0, 58.5),
    k("0", 61, 461.0, 58.5), k("-", 67, 507.0, 58.5), k("=", 73, 553.0, 58.5), kw("Backspace", 79, 599.0, 58.5, 86.0, 40.0),
    k("Num", 85, 714.0, 58.5), k("/", 91, 760.0, 58.5), k("*", 97, 806.0, 58.5), k("-", 103, 852.0, 58.5),
    kw("Tab", 2, 1.0, 104.5, 63.0, 40.0), k("Q", 8, 70.0, 104.5), k("W", 14, 116.0, 104.5), k("E", 20, 162.0, 104.5),
    k("R", 26, 208.0, 104.5), k("T", 32, 254.0, 104.5), k("Y", 38, 300.0, 104.5), k("U", 44, 346.0, 104.5), k("I", 50, 392.0, 104.5),
    k("O", 56, 438.0, 104.5), k("P", 62, 484.0, 104.5), k("[", 68, 530.0, 104.5), k("]", 74, 576.0, 104.5),
    kw("\\", 80, 622.0, 104.5, 63.0, 40.0), k("7", 86, 714.0, 104.5), k("8", 92, 760.0, 104.5), k("9", 98, 806.0, 104.5),
    kw("+", 104, 852.0, 104.5, 40.0, 86.0),
    kw("Caps", 3, 1.0, 150.5, 74.5, 40.0), k("A", 9, 81.5, 150.5), k("S", 15, 127.5, 150.5), k("D", 21, 173.5, 150.5),
    k("F", 27, 219.5, 150.5), k("G", 33, 265.5, 150.5), k("H", 39, 311.5, 150.5), k("J", 45, 357.5, 150.5), k("K", 51, 403.5, 150.5),
    k("L", 57, 449.5, 150.5), k(";", 63, 495.5, 150.5), k("'", 69, 541.5, 150.5), kw("Enter", 81, 587.5, 150.5, 97.5, 40.0),
    k("4", 87, 714.0, 150.5), k("5", 93, 760.0, 150.5), k("6", 99, 806.0, 150.5),
    kw("Shift", 4, 1.0, 196.5, 97.5, 40.0), k("Z", 16, 104.5, 196.5), k("X", 22, 150.5, 196.5), k("C", 28, 196.5, 196.5),
    k("V", 34, 242.5, 196.5), k("B", 40, 288.5, 196.5), k("N", 46, 334.5, 196.5), k("M", 52, 380.5, 196.5), k(",", 58, 426.5, 196.5),
    k(".", 64, 472.5, 196.5), k("/", 70, 518.5, 196.5), kw("Shift", 76, 564.5, 196.5, 74.5, 40.0), k("1", 88, 714.0, 196.5),
    k("2", 94, 760.0, 196.5), k("3", 100, 806.0, 196.5), kw("Enter", 105, 852.0, 196.5, 40.0, 86.0),
    k("↑", 82, 656.5, 208.0),
    kw("Ctrl", 5, 1.0, 242.5, 51.5, 40.0), kw("Win", 17, 58.5, 242.5, 51.5, 40.0), kw("Alt", 23, 116.0, 242.5, 51.5, 40.0),
    kw("", 41, 173.5, 242.5, 281.5, 40.0), k("Alt", 53, 461.0, 242.5), k("Fn", 59, 507.0, 242.5), k("Ctrl", 71, 553.0, 242.5),
    k("0", 95, 760.0, 242.5), k(".", 101, 806.0, 242.5),
    k("←", 77, 610.5, 254.0), k("↓", 83, 656.5, 254.0), k("→", 89, 702.5, 254.0),
];

/// A sample keyboard for screenshots (`glance.exe --preview`); never talks to hardware.
#[doc(hidden)]
pub fn demo() -> (Keyboard, Light) {
    (Keyboard { key: "akko:3098b".into(), name: "Akko 3098B".into(), firmware: "2.11".into(), path: vec![0], feat_len: 65, board: Board::Akko },
     Light { mode: 13, speed: 2, brightness: 4, rainbow: false, color: 0x72DDB5, option: 0, flags: 0 })
}

/// A sample Leobog Hi75C for screenshots; never talks to hardware.
#[doc(hidden)]
pub fn demo_leobog() -> (Keyboard, Vec<KeyCode>) {
    (Keyboard { key: "leobog:hi75c".into(), name: "Leobog Hi75C".into(), firmware: String::new(), path: vec![0], feat_len: 520, board: Board::Leobog }, crate::leobog::factory_base())
}

/// Drawing of the keyboard's keys, when known.
pub fn layout(k: &Keyboard) -> Option<&'static [KeyPos]> {
    match k.board {
        Board::Leobog => Some(crate::leobog::LAYOUT_HI75C),
        Board::Akko => (k.key == "akko:3098b").then_some(LAYOUT_3098B),
    }
}

fn model(id: u32) -> Option<(&'static str, &'static str)> {
    match id { 69 => Some(("akko:3098b", "Akko 3098B")), 138 => Some(("akko:mod003", "Akko MOD003")), _ => None }
}

fn ck(b: &mut [u8], n: usize) { let s: u32 = b[..n].iter().map(|v| *v as u32).sum(); b[n] = 0xFF - (s & 0xFF) as u8; }

// ---------------------------------------------------------------- pacing

static LAST: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_FLASH: Mutex<Option<Instant>> = Mutex::new(None);

/// Waits until `gap` after the previous report to any Akko keyboard.
fn pace(gap: Duration) {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = *last { let since = t.elapsed(); if since < gap { std::thread::sleep(gap - since); } }
    *last = Some(Instant::now());
}

fn quiet(d: Duration) { std::thread::sleep(d); *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now()); }

const REPORT_GAP: Duration = Duration::from_millis(150);
const PAGE_GAP: Duration = Duration::from_millis(100);
const FLASH_SETTLE: Duration = Duration::from_millis(2000);
const FLASH_BATCH_GAP: Duration = Duration::from_millis(10_000);
/// After a lighting change the board writes it to flash too.
const LIGHT_SETTLE: Duration = Duration::from_millis(1000);

fn set_report(d: &Dev, req: &[u8], gap: Duration) -> bool { pace(gap); d.set_feature(req) }
fn get_report(d: &Dev) -> Option<Vec<u8>> { pace(REPORT_GAP); d.get_feature(0) }

fn request(d: &Dev, args: &[u8]) -> Vec<u8> {
    let mut req = vec![0u8; d.coll.feat_len as usize];
    req[1..1 + args.len()].copy_from_slice(args);
    ck(&mut req[1..], 7);
    req
}

fn get(d: &Dev, op: u8) -> Result<Vec<u8>, String> {
    if !set_report(d, &request(d, &[op]), REPORT_GAP) { return Err("keyboard did not take the request".into()); }
    // An unknown or unfinished command answers with the previous reply: check the echo.
    let r = get_report(d).ok_or("keyboard did not answer")?;
    if r.get(1) != Some(&op) { return Err(format!("unexpected reply to {op:#04x}")); }
    Ok(r[1..].to_vec())
}

/// Raw 64-byte page of a bulk read (no echo; an echo of `op` means the page is not ready yet).
fn read_page(d: &Dev, args: &[u8]) -> Result<Vec<u8>, String> {
    for wait in [0u64, 50, 150] {
        if wait > 0 { std::thread::sleep(Duration::from_millis(wait)); }
        if !set_report(d, &request(d, args), REPORT_GAP) { return Err("keyboard did not take the request".into()); }
        let r = get_report(d).ok_or("keyboard did not answer")?;
        let page = r[1..].to_vec();
        if page.len() >= 64 && page[0] != args[0] { return Ok(page[..64].to_vec()); }
    }
    Err(format!("page {:#04x} {:?} not ready", args[0], &args[1..]))
}

/// Starts a flash batch: at least 10 s after the previous one.
fn flash_batch() {
    let mut last = LAST_FLASH.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = *last { let since = t.elapsed(); if since < FLASH_BATCH_GAP { std::thread::sleep(FLASH_BATCH_GAP - since); } }
    *last = Some(Instant::now());
}

fn open(k: &Keyboard) -> Result<Dev, String> {
    Dev::open(&Coll { path: k.path.clone(), vid: 0x3151, pid: 0x4002, page: 1, usage: 6, in_len: 0, out_len: 0, feat_len: k.feat_len }).ok_or_else(|| "cannot open the keyboard".into())
}

// ---------------------------------------------------------------- scan, lighting

pub fn scan(colls: &[Coll]) -> Vec<Keyboard> {
    let mut out = Vec::new();
    for c in colls.iter().filter(|c| c.vid == 0x3151 && c.pid == 0x4002 && c.page == 1 && c.usage == 6 && c.feat_len >= 65 && c.interface() == Some(0)) {
        let Some(d) = Dev::open(c) else { continue };
        let Ok(id) = get(&d, 0x8F) else { continue };
        let id = u32::from_le_bytes([id[1], id[2], id[3], id[4]]);
        let Some((key, name)) = model(id) else { continue };
        let firmware = get(&d, 0x80).map(|r| { let v = ((r[2] as u16) << 8) | r[1] as u16; format!("{}.{:02x}", v >> 8, v & 0xFF) }).unwrap_or_default();
        out.push(Keyboard { key: key.into(), name: name.into(), firmware, path: c.path.clone(), feat_len: c.feat_len, board: Board::Akko });
    }
    out
}

const NO_LIGHTING: &str = "lighting is set in the keyboard's own app";

pub fn read_light(k: &Keyboard) -> Result<Light, String> {
    if k.board != Board::Akko { return Err(NO_LIGHTING.into()); }
    let d = open(k)?;
    let r = get(&d, 0x87)?;
    let flags = r[4] & 0x0F;
    Ok(Light { mode: r[1], speed: 6u8.saturating_sub(r[2]).clamp(1, 5), brightness: r[3].min(4), rainbow: flags == 7, color: u32::from_be_bytes([0, r[5], r[6], r[7]]), option: r[4] >> 4, flags })
}

/// Effects this keyboard takes from Glance: 1..19 (20+ belong to other boards and are not safe to
/// send). 13, the per-key picture, is reached through `write_picture`.
pub fn modes(k: &Keyboard) -> Vec<(u8, &'static str)> {
    if k.board != Board::Akko { return Vec::new(); }
    MODES.iter().copied().filter(|(m, _)| *m <= 19).collect()
}

fn send_light(d: &Dev, l: &Light) -> Result<(), String> {
    let flags = if l.mode == 13 { 0 } else if l.rainbow { 7 } else { 8 };
    let [_, r, g, b] = if l.mode == 13 { [0, 0, 0xC8, 0xC8] } else { l.color.to_be_bytes() };
    let mut req = vec![0u8; d.coll.feat_len as usize];
    req[1..9].copy_from_slice(&[0x07, l.mode, 6 - l.speed.clamp(1, 5), l.brightness.min(4), (l.option << 4) | flags, r, g, b]);
    ck(&mut req[1..], 8);
    if !set_report(d, &req, REPORT_GAP) { return Err("keyboard did not take the lighting".into()); }
    quiet(LIGHT_SETTLE);
    Ok(())
}

pub fn write_light(k: &Keyboard, l: &Light) -> Result<(), String> {
    if !modes(k).iter().any(|(m, _)| *m == l.mode) { return Err(format!("effect {} is not offered on this keyboard", l.mode)); }
    let d = open(k)?;
    send_light(&d, l)?;
    let back = read_light(k)?;
    if back.mode != l.mode || back.brightness != l.brightness.min(4) { return Err("keyboard kept its old lighting".into()); }
    Ok(())
}

/// Uploads the per-key picture (0xRRGGBB per slot, 128 slots) and shows it (mode 13).
pub fn write_picture(k: &Keyboard, colors: &[u32]) -> Result<(), String> {
    if k.board != Board::Akko { return Err(NO_LIGHTING.into()); }
    let d = open(k)?;
    let before = read_light(k)?;
    let mut blob = [0u8; 384];
    for (i, c) in colors.iter().take(128).enumerate() { let [_, r, g, b] = c.to_be_bytes(); blob[3 * i..3 * i + 3].copy_from_slice(&[r, g, b]); }
    flash_batch();
    for page in 0..7u8 {
        let mut req = request(&d, &[0x0C, 0x00, 0x80, 0x01, page, 0, 0]);
        let start = page as usize * 56;
        let end = (start + 56).min(blob.len());
        req[9..9 + (end - start)].copy_from_slice(&blob[start..end]);
        if !set_report(&d, &req, PAGE_GAP) { return Err(format!("keyboard did not take colour page {page}")); }
    }
    quiet(FLASH_SETTLE);
    if before.mode != 13 { send_light(&d, &Light { mode: 13, ..before })?; }
    let back = read_light(k)?;
    if back.mode != 13 { return Err("keyboard did not switch to per-key colours".into()); }
    Ok(())
}

// ---------------------------------------------------------------- key map

/// A key's action: [type, a, b, c]. 00 00 HID 00 = key (HID usage), 0A 01 00 00 = Fn,
/// 03 00 lo hi = media (consumer usage), 09 mode index 00 = on-board macro, 00 00 00 00 = off
/// (on the Fn layer: same as the base layer).
pub type KeyCode = [u8; 4];

/// The profile the keyboard uses now (0..3; Leobog boards have one key map: 0).
pub fn profile(k: &Keyboard) -> Result<u8, String> {
    if k.board == Board::Leobog { return Ok(0); }
    let d = open(k)?;
    Ok(get(&d, 0x85)?[1].min(3))
}

/// The 128 slots of a layer (base or Fn) of `profile`.
pub fn read_layer(k: &Keyboard, profile: u8, fn_layer: bool) -> Result<Vec<KeyCode>, String> {
    if k.board == Board::Leobog { return if profile == 0 { crate::leobog::read_layer(k, fn_layer) } else { Err("no such profile".into()) }; }
    let d = open(k)?;
    let op = if fn_layer { 0x90 } else { 0x89 };
    let mut raw = Vec::with_capacity(512);
    for page in 0..8u8 { raw.extend(read_page(&d, &[op, profile, page])?); }
    Ok(raw.chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect())
}

/// Writes a whole layer (slots 0..125 travel; 126/127 are not part of the upload) and reads it back.
pub fn write_layer(k: &Keyboard, profile: u8, fn_layer: bool, slots: &[KeyCode]) -> Result<(), String> {
    if k.board == Board::Leobog { return if profile == 0 { crate::leobog::write_layer(k, fn_layer, slots) } else { Err("no such profile".into()) }; }
    if slots.len() < 126 { return Err("key map too short".into()); }
    let d = open(k)?;
    let mut matrix = [0u8; 512];
    for (i, c) in slots.iter().take(128).enumerate() { matrix[4 * i..4 * i + 4].copy_from_slice(c); }
    let op = if fn_layer { 0x10 } else { 0x09 };
    flash_batch();
    for page in 0..9u8 {
        let mut req = request(&d, &[op, profile, 0xF8, 0x01, page, 0, 0]);
        let start = page as usize * 56;
        let end = (start + 56).min(512);
        req[9..9 + (end - start)].copy_from_slice(&matrix[start..end]);
        if !set_report(&d, &req, PAGE_GAP) { return Err(format!("keyboard did not take key page {page}")); }
    }
    quiet(FLASH_SETTLE);
    let back = read_layer(k, profile, fn_layer)?;
    if back[..126] != slots[..126] { return Err("key map did not read back as written".into()); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_match_sharkfin_packets() {
        // sharkfin's mode-13 LEDPARAM: 07 0D 03 04 00 00 C8 C8 54
        let mut b = [0x07, 0x0D, 0x03, 0x04, 0x00, 0x00, 0xC8, 0xC8, 0];
        ck(&mut b, 8);
        assert_eq!(b[8], 0x54);
        // USERPIC page header: ck7 = 0x72 - page
        for page in 0..7u8 { let mut h = [0x0C, 0, 0x80, 0x01, page, 0, 0, 0]; ck(&mut h, 7); assert_eq!(h[7], 0x72 - page); }
        // identify
        let mut i = [0x8F, 0, 0, 0, 0, 0, 0, 0]; ck(&mut i, 7); assert_eq!(i[7], 0x70);
    }

    #[test]
    fn layout_slots_are_unique_and_fit_the_upload() {
        let mut seen = std::collections::HashSet::new();
        for kp in LAYOUT_3098B { assert!(kp.slot < 126, "{}", kp.label); assert!(seen.insert(kp.slot), "slot {} twice", kp.slot); }
        assert_eq!(LAYOUT_3098B.len(), 98);
    }
}
