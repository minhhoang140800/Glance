//! Akko keyboards on the RoYuan "yc500" firmware (USB 3151:4002: 3098B, MOD003), lighting only.
//! Protocol from sharkfin (dniminenn/sharkfin docs/PROTOCOL.md, GPL-3.0), checked on a 3098B (id 69,
//! firmware 2.11): 64-byte feature reports, report id 0, on the keyboard collection of interface 0.
//!   GET: send [op | 0x80, 0.., ck7] then read the feature report back; SET: [op, data.., ck].
//!   ck7 = 0xFF - sum(bytes 0..6) at byte 7; LEDPARAM uses ck8 = 0xFF - sum(bytes 0..7) at byte 8.
//!   0x8F identify -> [8F, id u32 LE]; 0x80 firmware -> [80, lo, hi] (hex digits, 0x0211 = 2.11)
//!   0x87 / 0x07 LEDPARAM: [op, mode, speed 1..5 (1 fastest), brightness 0..4, option<<4 | flags, R, G, B, ck8]
//!   3098B flags: 7 = rainbow, 8 = fixed colour (most other boards are the other way round).
//! Nothing else is ever written (no keymap, no options, no erase / boot opcodes).
use crate::hid::{Coll, Dev};

#[derive(Clone, Debug, PartialEq)]
pub struct Keyboard {
    /// "akko:3098b"
    pub key: String,
    pub name: String,
    pub firmware: String,
    pub(crate) path: Vec<u16>,
    pub(crate) feat_len: u16,
}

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

/// Lighting modes of the yc500 family: (wire value, name). 13 is the per-key picture made in the
/// Akko app; Glance switches to it but cannot edit it.
pub const MODES: [(u8, &str); 21] = [
    (1, "Static"), (2, "Breathing"), (3, "Spectrum"), (4, "Wave"), (5, "Ripple"), (6, "Star dots"), (7, "Flow"),
    (8, "Key shadow"), (9, "Layers"), (10, "Sine"), (11, "Spring"), (12, "Neon"), (13, "Custom (per key)"), (14, "Radiant"),
    (15, "Loop"), (16, "Colour grid"), (17, "Snowfall"), (18, "Meteor"), (19, "Silent snow"), (23, "Train"), (24, "Endless"),
];

fn model(id: u32) -> Option<(&'static str, &'static str)> {
    match id { 69 => Some(("akko:3098b", "Akko 3098B")), 138 => Some(("akko:mod003", "Akko MOD003")), _ => None }
}

fn ck(b: &mut [u8], n: usize) { let s: u32 = b[..n].iter().map(|v| *v as u32).sum(); b[n] = 0xFF - (s & 0xFF) as u8; }

/// The yc500 control endpoint stalls when reports come too fast (sharkfin measured: 7 reports per
/// 500 ms killed it after about 13; 7 per 3 s was fine) and only unplugging brings it back. Every
/// report to an Akko keyboard therefore waits until 450 ms after the previous one.
fn pace() {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = *last {
        let gap = std::time::Duration::from_millis(450);
        let since = t.elapsed();
        if since < gap { std::thread::sleep(gap - since); }
    }
    *last = Some(std::time::Instant::now());
}

fn set_report(d: &Dev, req: &[u8]) -> bool { pace(); d.set_feature(req) }
fn get_report(d: &Dev) -> Option<Vec<u8>> { pace(); d.get_feature(0) }

fn get(d: &Dev, op: u8) -> Result<Vec<u8>, String> {
    let mut req = vec![0u8; d.coll.feat_len as usize];
    req[1] = op;
    ck(&mut req[1..], 7);
    if !set_report(d, &req) { return Err("keyboard did not take the request".into()); }
    // One read only (each report counts against the stall limit); an unknown or unfinished command
    // answers with the previous reply, so the echo is checked.
    let r = get_report(d).ok_or("keyboard did not answer")?;
    if r.get(1) != Some(&op) { return Err(format!("unexpected reply to {op:#04x}")); }
    Ok(r[1..].to_vec())
}

fn open_coll(path: &[u16], feat_len: u16) -> Option<Dev> {
    Dev::open(&Coll { path: path.to_vec(), vid: 0x3151, pid: 0x4002, page: 1, usage: 6, in_len: 0, out_len: 0, feat_len })
}

pub fn scan(colls: &[Coll]) -> Vec<Keyboard> {
    let mut out = Vec::new();
    for c in colls.iter().filter(|c| c.vid == 0x3151 && c.pid == 0x4002 && c.page == 1 && c.usage == 6 && c.feat_len >= 64 && c.interface() == Some(0)) {
        let Some(d) = Dev::open(c) else { continue };
        let Ok(id) = get(&d, 0x8F) else { continue };
        let id = u32::from_le_bytes([id[1], id[2], id[3], id[4]]);
        let Some((key, name)) = model(id) else { continue };
        let firmware = get(&d, 0x80).map(|r| { let v = ((r[2] as u16) << 8) | r[1] as u16; format!("{}.{:02x}", v >> 8, v & 0xFF) }).unwrap_or_default();
        out.push(Keyboard { key: key.into(), name: name.into(), firmware, path: c.path.clone(), feat_len: c.feat_len });
    }
    out
}

pub fn read_light(k: &Keyboard) -> Result<Light, String> {
    let d = open_coll(&k.path, k.feat_len).ok_or("cannot open the keyboard")?;
    let r = get(&d, 0x87)?;
    let flags = r[4] & 0x0F;
    Ok(Light { mode: r[1], speed: 6u8.saturating_sub(r[2]).clamp(1, 5), brightness: r[3].min(4), rainbow: flags == 7, color: u32::from_be_bytes([0, r[5], r[6], r[7]]), option: r[4] >> 4, flags })
}

/// Effects this keyboard takes from Glance. The 3098B (and boards like it) have 1..19; 13 is the
/// per-key picture and is never sent alone; 20+ belong to other boards (sending one is not safe).
pub fn modes(_k: &Keyboard) -> Vec<(u8, &'static str)> {
    MODES.iter().copied().filter(|(m, _)| *m <= 19 && *m != 13).collect()
}

pub fn write_light(k: &Keyboard, l: &Light) -> Result<(), String> {
    if !modes(k).iter().any(|(m, _)| *m == l.mode) { return Err(format!("effect {} is not offered on this keyboard", l.mode)); }
    // Mode 13 (per-key picture) waits for the picture after LEDPARAM: sent alone, the 3098B stopped
    // answering settings requests until it was plugged in again. Never sent.
    if l.mode == 13 { return Err("the per-key effect is set in the Akko app".into()); }
    let d = open_coll(&k.path, k.feat_len).ok_or("cannot open the keyboard")?;
    // Mode 13 keeps the picture's own bytes; the other modes take rainbow (7) or fixed colour (8).
    let flags = if l.mode == 13 { l.flags } else if l.rainbow { 7 } else { 8 };
    let [_, r, g, b] = l.color.to_be_bytes();
    let mut req = vec![0u8; d.coll.feat_len as usize];
    req[1..9].copy_from_slice(&[0x07, l.mode, 6 - l.speed.clamp(1, 5), l.brightness.min(4), (l.option << 4) | flags, r, g, b]);
    ck(&mut req[1..], 8);
    if !set_report(&d, &req) { return Err("keyboard did not take the lighting".into()); }
    let back = read_light(k)?;
    if back.mode != l.mode || back.brightness != l.brightness.min(4) { return Err("keyboard kept its old lighting".into()); }
    Ok(())
}

