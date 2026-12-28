//! Leobog Hi75C Pro over its cable (SinoWealth 258A:010C, model byte A3): key map of the base and Fn
//! layers. Decoded from USB captures of LEOBOG ONE (28/12/2026) and checked on the keyboard; the
//! request layout matches Zetsukae/leobog-hi75c-pro-patch PROTOCOL.md (0x82 model, 0x84 config).
//!   Vendor collection: interface 1, usage page FF00 usage 1, feature report 06 of 520 bytes.
//!   Header: 06 cmd b2 00 01 00 len_lo len_hi, then data; bit 7 of cmd = read. A read is a
//!   SET_REPORT of the header followed by GET_REPORT(06), whose reply echoes the header.
//!   82 01 00 01 00 06 00 -> model: data 03 00 00 00 00 A3
//!   83 layer 00 01 00 00 02 -> key map, 512 bytes (layer 0 = base, 1 = Fn); 03 ... writes it (the
//!   whole layer in one report, as LEOBOG ONE does). Data ends with 5A A5.
//!   One key = 4 bytes at 4 * slot: 00 mods 00 usage = key (mods = HID modifier bits, a lone
//!   modifier key has usage 0), 02 00 00 usage = media (consumer usage), 0D 00 00 00 = Fn,
//!   07 / 08 .. = keyboard functions (lighting, connection: kept as they are), 00 00 00 00 = off
//!   (on the Fn layer: same as base). Slot = column * 6 + row.
//! Never sent: report id 05 (it starts the bootloader), lighting or config writes.
use crate::akko::{Board, KeyCode, KeyPos, Keyboard};
use crate::hid::{Coll, Dev};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(crate) const VID: u16 = 0x258A;
pub(crate) const PID: u16 = 0x010C;
const LEN: usize = 520;

fn is_vendor(c: &Coll) -> bool { c.vid == VID && c.pid == PID && c.interface() == Some(1) && c.page == 0xFF00 && c.usage == 1 && c.feat_len as usize == LEN }

static LAST: Mutex<Option<Instant>> = Mutex::new(None);
/// LEOBOG ONE leaves ~20 ms between reports; keep a little more.
fn pace() {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = *last { let gap = Duration::from_millis(40); let since = t.elapsed(); if since < gap { std::thread::sleep(gap - since); } }
    *last = Some(Instant::now());
}

fn read(d: &Dev, header: [u8; 8]) -> Result<Vec<u8>, String> {
    debug_assert!(header[0] == 0x06 && header[1] & 0x80 != 0);
    // Another program (BatteryHub's status poll) may ask in between: retry until the echo matches.
    for _ in 0..4 {
        pace();
        if !d.set_feature(&header) { return Err("keyboard did not take the request".into()); }
        std::thread::sleep(Duration::from_millis(25));
        if let Some(r) = d.get_feature(0x06) { if r.len() >= LEN && r[..8] == header { return Ok(r[..LEN].to_vec()); } }
    }
    Err(format!("no reply to {:#04x}", header[1]))
}

fn model(d: &Dev) -> Option<u8> { read(d, [0x06, 0x82, 0x01, 0x00, 0x01, 0x00, 0x06, 0x00]).ok().map(|r| r[13]) }

pub(crate) fn scan(colls: &[Coll]) -> Vec<Keyboard> {
    let mut out = Vec::new();
    for c in colls.iter().filter(|c| is_vendor(c)) {
        let Some(d) = Dev::open(c) else { continue };
        if model(&d) != Some(0xA3) { continue }
        out.push(Keyboard { key: "leobog:hi75c".into(), name: "Leobog Hi75C".into(), firmware: String::new(), path: c.path.clone(), feat_len: c.feat_len, board: Board::Leobog });
    }
    out
}

fn open(k: &Keyboard) -> Result<Dev, String> {
    let c = crate::hid::enumerate().into_iter().find(|c| c.path == k.path && is_vendor(c)).ok_or("keyboard unplugged")?;
    let d = Dev::open(&c).ok_or("cannot open the keyboard")?;
    if model(&d) != Some(0xA3) { return Err("not a Hi75C any more".into()); }
    Ok(d)
}

fn layer_header(write: bool, fn_layer: bool) -> [u8; 8] { [0x06, if write { 0x03 } else { 0x83 }, fn_layer as u8, 0x00, 0x01, 0x00, 0x00, 0x02] }

fn read_raw(d: &Dev, fn_layer: bool) -> Result<Vec<u8>, String> {
    let r = read(d, layer_header(false, fn_layer))?;
    if r[518..520] != [0x5A, 0xA5] { return Err("key map without its end mark".into()); }
    Ok(r)
}

const MOD_BITS: [u8; 8] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80];

/// Keyboard entry -> the app's key code (Akko form). Lossless: `encode(decode(e)) == e`.
pub(crate) fn decode(e: [u8; 4]) -> KeyCode {
    let bit = |m: u8| MOD_BITS.iter().position(|b| *b == m).map(|i| 0xE0 + i as u8);
    match e {
        [0, 0, 0, 0] => [0, 0, 0, 0],
        [0, 0, 0, u] if u != 0 && !(0xE0..=0xE7).contains(&u) => [0, 0, u, 0],
        [0, m, 0, 0] if bit(m).is_some() => [0, 0, bit(m).unwrap(), 0],
        [0, m, 0, u] if u != 0 && !(0xE0..=0xE7).contains(&u) && bit(m).is_some() => [0, bit(m).unwrap(), u, 0],
        [0x02, 0, 0, u] => [3, 0, u, 0],
        [0x0D, 0, 0, 0] => [0x0A, 1, 0, 0],
        // Anything else is kept as it is, tagged (the app shows "Keyboard function").
        [t, a, b, c] => [0x80 | t, a, b, c],
    }
}

/// The app's key code -> keyboard entry.
pub(crate) fn encode(c: KeyCode) -> Result<[u8; 4], String> {
    let mask = |h: u8| (0xE0..=0xE7).contains(&h).then(|| MOD_BITS[(h - 0xE0) as usize]);
    Ok(match c {
        [0, 0, 0, 0] => [0, 0, 0, 0],
        [0, 0, u, 0] if mask(u).is_some() => [0, mask(u).unwrap(), 0, 0],
        [0, 0, u, 0] => [0, 0, 0, u],
        [0, m, u, 0] if mask(m).is_some() && mask(u).is_none() => [0, mask(m).unwrap(), 0, u],
        [3, 0, u, 0] => [0x02, 0, 0, u],
        [0x0A, 1, 0, 0] => [0x0D, 0, 0, 0],
        [t, a, b, x] if t & 0x80 != 0 => [t & 0x7F, a, b, x],
        _ => return Err(format!("this keyboard cannot send {c:02X?}")),
    })
}

/// The 128 slots of a layer (slot 127 holds the end mark and is not a key).
pub(crate) fn read_layer(k: &Keyboard, fn_layer: bool) -> Result<Vec<KeyCode>, String> {
    let d = open(k)?;
    let r = read_raw(&d, fn_layer)?;
    Ok(r[8..].chunks(4).map(|c| decode([c[0], c[1], c[2], c[3]])).collect())
}

/// The write report for `slots` over the layer as read now (`now`, 520 bytes).
pub(crate) fn layer_packet(now: &[u8], fn_layer: bool, slots: &[KeyCode]) -> Result<Vec<u8>, String> {
    let mut pkt = now.to_vec();
    pkt[..8].copy_from_slice(&layer_header(true, fn_layer));
    for (i, c) in slots.iter().take(127).enumerate() { pkt[8 + 4 * i..12 + 4 * i].copy_from_slice(&encode(*c)?); }
    pkt[518..520].copy_from_slice(&[0x5A, 0xA5]);
    Ok(pkt)
}

/// Writes a whole layer and reads it back.
pub(crate) fn write_layer(k: &Keyboard, fn_layer: bool, slots: &[KeyCode]) -> Result<(), String> {
    if slots.len() < 127 { return Err("key map too short".into()); }
    let d = open(k)?;
    let now = read_raw(&d, fn_layer)?;
    let pkt = layer_packet(&now, fn_layer, slots)?;
    if pkt[8..] == now[8..] { return Ok(()); }
    pace();
    if !d.set_feature(&pkt) { return Err("keyboard did not take the key map".into()); }
    std::thread::sleep(Duration::from_millis(300));
    let back = read_raw(&d, fn_layer)?;
    if back[8..] != pkt[8..] { return Err("key map did not read back as written".into()); }
    Ok(())
}

const U: f32 = 46.0;
const fn key(label: &'static str, slot: u8, u: f32, row: usize) -> KeyPos { kw(label, slot, u, row, 1.0) }
const fn kw(label: &'static str, slot: u8, u: f32, row: usize, w: f32) -> KeyPos {
    const ROWS: [f32; 6] = [1.0, 58.5, 104.5, 150.5, 196.5, 242.5];
    KeyPos { label, slot, x: 1.0 + u * U, y: ROWS[row], w: w * U - 6.0, h: 40.0 }
}

/// Hi75C Pro (75 %, knob top right), slots from the factory key map.
pub const LAYOUT_HI75C: &[KeyPos] = &[
    key("Esc", 0, 0.0, 0), key("F1", 12, 1.25, 0), key("F2", 18, 2.25, 0), key("F3", 24, 3.25, 0), key("F4", 30, 4.25, 0),
    key("F5", 36, 5.5, 0), key("F6", 42, 6.5, 0), key("F7", 48, 7.5, 0), key("F8", 54, 8.5, 0), key("F9", 60, 9.75, 0),
    key("F10", 66, 10.75, 0), key("F11", 72, 11.75, 0), key("F12", 78, 12.75, 0), key("Knob", 84, 15.25, 0),
    key("`", 1, 0.0, 1), key("1", 7, 1.0, 1), key("2", 13, 2.0, 1), key("3", 19, 3.0, 1), key("4", 25, 4.0, 1), key("5", 31, 5.0, 1),
    key("6", 37, 6.0, 1), key("7", 43, 7.0, 1), key("8", 49, 8.0, 1), key("9", 55, 9.0, 1), key("0", 61, 10.0, 1), key("-", 67, 11.0, 1),
    key("=", 73, 12.0, 1), kw("Backspace", 79, 13.0, 1, 2.0), key("Del", 85, 15.25, 1),
    kw("Tab", 2, 0.0, 2, 1.5), key("Q", 8, 1.5, 2), key("W", 14, 2.5, 2), key("E", 20, 3.5, 2), key("R", 26, 4.5, 2), key("T", 32, 5.5, 2),
    key("Y", 38, 6.5, 2), key("U", 44, 7.5, 2), key("I", 50, 8.5, 2), key("O", 56, 9.5, 2), key("P", 62, 10.5, 2), key("[", 68, 11.5, 2),
    key("]", 74, 12.5, 2), kw("\\", 80, 13.5, 2, 1.5), key("PgUp", 86, 15.25, 2),
    kw("Caps", 3, 0.0, 3, 1.75), key("A", 9, 1.75, 3), key("S", 15, 2.75, 3), key("D", 21, 3.75, 3), key("F", 27, 4.75, 3), key("G", 33, 5.75, 3),
    key("H", 39, 6.75, 3), key("J", 45, 7.75, 3), key("K", 51, 8.75, 3), key("L", 57, 9.75, 3), key(";", 63, 10.75, 3), key("'", 69, 11.75, 3),
    kw("Enter", 81, 12.75, 3, 2.25), key("PgDn", 87, 15.25, 3),
    kw("Shift", 4, 0.0, 4, 2.25), key("Z", 10, 2.25, 4), key("X", 16, 3.25, 4), key("C", 22, 4.25, 4), key("V", 28, 5.25, 4), key("B", 34, 6.25, 4),
    key("N", 40, 7.25, 4), key("M", 46, 8.25, 4), key(",", 52, 9.25, 4), key(".", 58, 10.25, 4), key("/", 64, 11.25, 4),
    kw("Shift", 70, 12.25, 4, 1.75), key("↑", 82, 14.25, 4), key("PrtSc", 88, 15.25, 4),
    kw("Ctrl", 5, 0.0, 5, 1.25), kw("Win", 11, 1.25, 5, 1.25), kw("Alt", 17, 2.5, 5, 1.25), kw("", 35, 3.75, 5, 6.25),
    key("Alt", 53, 10.0, 5), key("Fn", 59, 11.0, 5), key("Ctrl", 65, 12.0, 5), key("←", 77, 13.25, 5), key("↓", 83, 14.25, 5), key("→", 89, 15.25, 5),
];

/// Factory base layer of a Hi75C Pro as read from one (slot, entry); every key of `LAYOUT_HI75C`.
pub(crate) const FACTORY_BASE: &[(usize, [u8; 4])] = &[
    (0, [0x00, 0x00, 0x00, 0x29]), (1, [0x00, 0x00, 0x00, 0x35]), (2, [0x00, 0x00, 0x00, 0x2B]), (3, [0x00, 0x00, 0x00, 0x39]),
    (4, [0x00, 0x02, 0x00, 0x00]), (5, [0x00, 0x01, 0x00, 0x00]), (7, [0x00, 0x00, 0x00, 0x1E]), (8, [0x00, 0x00, 0x00, 0x14]),
    (9, [0x00, 0x00, 0x00, 0x04]), (10, [0x00, 0x00, 0x00, 0x1D]), (11, [0x00, 0x08, 0x00, 0x00]),
    (12, [0x00, 0x00, 0x00, 0x3A]), (13, [0x00, 0x00, 0x00, 0x1F]), (14, [0x00, 0x00, 0x00, 0x1A]),
    (15, [0x00, 0x00, 0x00, 0x16]), (16, [0x00, 0x00, 0x00, 0x1B]), (17, [0x00, 0x04, 0x00, 0x00]),
    (18, [0x00, 0x00, 0x00, 0x3B]), (19, [0x00, 0x00, 0x00, 0x20]), (20, [0x00, 0x00, 0x00, 0x08]),
    (21, [0x00, 0x00, 0x00, 0x07]), (22, [0x00, 0x00, 0x00, 0x06]), (24, [0x00, 0x00, 0x00, 0x3C]),
    (25, [0x00, 0x00, 0x00, 0x21]), (26, [0x00, 0x00, 0x00, 0x15]), (27, [0x00, 0x00, 0x00, 0x09]),
    (28, [0x00, 0x00, 0x00, 0x19]), (30, [0x00, 0x00, 0x00, 0x3D]), (31, [0x00, 0x00, 0x00, 0x22]),
    (32, [0x00, 0x00, 0x00, 0x17]), (33, [0x00, 0x00, 0x00, 0x0A]), (34, [0x00, 0x00, 0x00, 0x05]),
    (35, [0x00, 0x00, 0x00, 0x2C]), (36, [0x00, 0x00, 0x00, 0x3E]), (37, [0x00, 0x00, 0x00, 0x23]),
    (38, [0x00, 0x00, 0x00, 0x1C]), (39, [0x00, 0x00, 0x00, 0x0B]), (40, [0x00, 0x00, 0x00, 0x11]),
    (42, [0x00, 0x00, 0x00, 0x3F]), (43, [0x00, 0x00, 0x00, 0x24]), (44, [0x00, 0x00, 0x00, 0x18]),
    (45, [0x00, 0x00, 0x00, 0x0D]), (46, [0x00, 0x00, 0x00, 0x10]), (48, [0x00, 0x00, 0x00, 0x40]),
    (49, [0x00, 0x00, 0x00, 0x25]), (50, [0x00, 0x00, 0x00, 0x0C]), (51, [0x00, 0x00, 0x00, 0x0E]),
    (52, [0x00, 0x00, 0x00, 0x36]), (53, [0x00, 0x40, 0x00, 0x00]), (54, [0x00, 0x00, 0x00, 0x41]),
    (55, [0x00, 0x00, 0x00, 0x26]), (56, [0x00, 0x00, 0x00, 0x12]), (57, [0x00, 0x00, 0x00, 0x0F]),
    (58, [0x00, 0x00, 0x00, 0x37]), (59, [0x0D, 0x00, 0x00, 0x00]), (60, [0x00, 0x00, 0x00, 0x42]),
    (61, [0x00, 0x00, 0x00, 0x27]), (62, [0x00, 0x00, 0x00, 0x13]), (63, [0x00, 0x00, 0x00, 0x33]),
    (64, [0x00, 0x00, 0x00, 0x38]), (65, [0x00, 0x10, 0x00, 0x00]), (66, [0x00, 0x00, 0x00, 0x43]),
    (67, [0x00, 0x00, 0x00, 0x2D]), (68, [0x00, 0x00, 0x00, 0x2F]), (69, [0x00, 0x00, 0x00, 0x34]),
    (70, [0x00, 0x20, 0x00, 0x00]), (72, [0x00, 0x00, 0x00, 0x44]), (73, [0x00, 0x00, 0x00, 0x2E]),
    (74, [0x00, 0x00, 0x00, 0x30]), (77, [0x00, 0x00, 0x00, 0x50]), (78, [0x00, 0x00, 0x00, 0x45]),
    (79, [0x00, 0x00, 0x00, 0x2A]), (80, [0x00, 0x00, 0x00, 0x31]), (81, [0x00, 0x00, 0x00, 0x28]),
    (82, [0x00, 0x00, 0x00, 0x52]), (83, [0x00, 0x00, 0x00, 0x51]), (84, [0x07, 0x00, 0x00, 0x1D]),
    (85, [0x00, 0x00, 0x00, 0x4C]), (86, [0x00, 0x00, 0x00, 0x4B]), (87, [0x00, 0x00, 0x00, 0x4E]),
    (88, [0x00, 0x00, 0x00, 0x46]), (89, [0x00, 0x00, 0x00, 0x4F]),
];

/// The factory base layer in the app's key codes (screenshots).
pub(crate) fn factory_base() -> Vec<KeyCode> {
    let mut v = vec![[0u8; 4]; 128];
    for (s, e) in FACTORY_BASE { v[*s] = decode(*e); }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Base layer as read from the keyboard (A remapped to B by LEOBOG ONE at slot 9).
    fn factory() -> Vec<u8> {
        let mut r = vec![0u8; LEN];
        r[..8].copy_from_slice(&[0x06, 0x83, 0, 0, 1, 0, 0, 2]);
        let keys: &[(usize, [u8; 4])] = &[
            (0, [0, 0, 0, 0x29]), (4, [0, 2, 0, 0]), (5, [0, 1, 0, 0]), (9, [0, 0, 0, 0x05]), (11, [0, 8, 0, 0]), (34, [0, 0, 0, 0x05]),
            (53, [0, 0x40, 0, 0]), (59, [0x0D, 0, 0, 0]), (65, [0, 0x10, 0, 0]), (70, [0, 0x20, 0, 0]), (84, [0x07, 0, 0, 0x1D]), (89, [0, 0, 0, 0x4F]),
        ];
        for (s, e) in keys { r[8 + 4 * s..12 + 4 * s].copy_from_slice(e); }
        r[518] = 0x5A; r[519] = 0xA5;
        r
    }

    #[test]
    fn entries_round_trip() {
        let r = factory();
        for c in r[8..].chunks(4) { let e = [c[0], c[1], c[2], c[3]]; assert_eq!(encode(decode(e)).unwrap(), e); }
        for e in [[0x08, 0x03, 0x02, 0x00], [0x02, 0, 0, 0xE9], [0x07, 0, 0, 0x04], [0, 0x02, 0, 0x1E]] { assert_eq!(encode(decode(e)).unwrap(), e); }
        assert_eq!(decode([0, 0x02, 0, 0]), [0, 0, 0xE1, 0]);
        assert_eq!(decode([0, 0x01, 0, 0x06]), [0, 0xE0, 0x06, 0]);
        assert_eq!(decode([0x02, 0, 0, 0xCD]), [3, 0, 0xCD, 0]);
    }

    #[test]
    fn a_to_a_packet_matches_leobog_one() {
        // LEOBOG ONE's write that put A back: same bytes as the read with cmd 03 and slot 9 = 04.
        let now = factory();
        let mut slots: Vec<KeyCode> = now[8..].chunks(4).map(|c| decode([c[0], c[1], c[2], c[3]])).collect();
        slots[9] = [0, 0, 0x04, 0];
        let pkt = layer_packet(&now, false, &slots).unwrap();
        let mut want = now.clone();
        want[1] = 0x03;
        want[8 + 36 + 3] = 0x04;
        assert_eq!(pkt, want);
    }

    #[test]
    fn layout_slots_are_unique_keys() {
        let mut seen = std::collections::HashSet::new();
        for kp in LAYOUT_HI75C { assert!(kp.slot < 127); assert!(seen.insert(kp.slot), "slot {} twice", kp.slot); assert!(kp.x + kp.w <= 893.0 && kp.y + kp.h <= 295.0); }
        assert_eq!(LAYOUT_HI75C.len(), 82);
        for (s, _) in FACTORY_BASE { assert!(LAYOUT_HI75C.iter().any(|k| k.slot as usize == *s), "factory key {s} not drawn"); }
        assert_eq!(FACTORY_BASE.len(), 82);
    }
}
