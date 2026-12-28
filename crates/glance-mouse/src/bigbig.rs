//! BIGBIG WON controllers (Gale Hall, Rainbow 2 / 3, Blitz 2... on Zikway firmware) on the 413D:2104
//! dongle or cable: button map, turbo, macros on the back buttons, polling rate.
//! Protocol: deddroid/padtune docs/PROTOCOL.md, checked against a USB capture of BIGBIG WON
//! Assistants 1.0.7.7 saving macros on a Gale Hall over its dongle (28/12/2026): same profile
//! (`280_v36`, CRC 0388) and the same macro records.
//!   Config collection: interface 2, usage page FF7A usage 1, 64-byte reports, no report id.
//!   Short frame  A5 len cmd payload… sum      (len = whole frame, sum = 8-bit sum of the bytes before)
//!   Long frame   A4 len op seq data… sum      (blob fragments numbered from 1, ≤ 59 data bytes)
//!   Blob         CRC-16/MODBUS BE over blob[2..], then the blob length BE, then the fields.
//!   D6 read profile / D7 write profile (ACK a5 05 d7 00 81), D5 macro list, D9 SS read macro,
//!   D8 write macro ([slot] + record, ACK a5 05 d8 00 82), 0E save (sent by the official tool after
//!   macros), F6 polling rate (2 = 250, 1 = 500, 0 = 1000, 3 = 2000 Hz).
//! Never sent: 1A (factory reset), 1B (calibration), D4 (mode set), D2 (pauses the pad's output).
use crate::hid::{Coll, Dev};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const VID: u16 = 0x413D;
pub const PID: u16 = 0x2104;
/// Profile `280_v36`: the only layout Glance edits (other lengths are shown read-only).
pub const PROFILE_LEN: usize = 0x118;
/// Key map: 32 entries of 4 bytes, indexed by key slot.
const KEYMAP: usize = 0x98;
const TURBO: usize = 0x74;
const TURBO_SPEED: usize = 0x78;

#[derive(Clone, Debug, PartialEq)]
pub struct Pad {
    /// "bigbig:<model>" (model marker from E2, e.g. "bigbig:ZJ-C1pro").
    pub key: String,
    pub name: String,
    pub model: String,
    pub cable: bool,
    pub(crate) path: Vec<u16>,
}

/// Key slots (bit numbers of the key report) with their names, in the order the app lists them.
pub const SLOTS: &[(u8, &str)] = &[
    (0, "A"), (1, "B"), (3, "X"), (4, "Y"), (6, "LB"), (7, "RB"), (8, "LT"), (9, "RT"),
    (10, "View"), (11, "Menu"), (13, "L3"), (14, "R3"), (16, "Up"), (17, "Down"), (18, "Left"), (19, "Right"),
    (23, "M1"), (24, "M2"), (25, "M3"), (26, "M4"),
];

pub fn slot_name(slot: u8) -> String {
    SLOTS.iter().find(|s| s.0 == slot).map(|s| s.1.to_string()).unwrap_or_else(|| format!("key {slot}"))
}

/// What one key does, from the profile key map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Map {
    /// Factory: the key itself (and its macro, for M1..M4).
    Default,
    /// Sends controller button `slot` instead.
    Button(u8),
    Off,
    /// A keyboard key on the controller's HID keyboard interface: modifiers, usage (shown, kept).
    Keyboard(u8, u8, u8),
    /// Anything else, kept as it is.
    Other([u8; 4]),
}

impl Map {
    pub fn decode(e: [u8; 4]) -> Map {
        match e {
            [0, 0, 0, 0] => Map::Default,
            [1, 0xFF, 0, 0] => Map::Off,
            [1, t, 0, 0] if t < 32 => Map::Button(t),
            [2, m, k1, k2] => Map::Keyboard(m, k1, k2),
            e => Map::Other(e),
        }
    }
    pub fn encode(self) -> [u8; 4] {
        match self {
            Map::Default => [0; 4],
            Map::Off => [1, 0xFF, 0, 0],
            Map::Button(t) => [1, t, 0, 0],
            Map::Keyboard(m, a, b) => [2, m, a, b],
            Map::Other(e) => e,
        }
    }
}

/// One macro step: hold `keys` (key-slot bits) and the sticks for `ms` (multiple of 8, ≤ 32760).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub ms: u16,
    pub keys: u32,
    /// RX, RY, LX, LY (signed, ±127).
    pub analog: [i8; 4],
    /// Bit 0 of the first byte (unknown meaning, kept).
    pub marker: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Macro {
    pub slot: u8,
    /// Key slot of the back button that plays it (0x17 = M1 .. 0x1A = M4), 0x20 = unbound.
    pub run_key: u8,
    pub enabled: bool,
    /// Header bytes 8 and 9 (unknown, kept; the official tool writes 00 0C).
    pub p8: u8,
    pub p9: u8,
    pub steps: Vec<Step>,
}

pub const UNBOUND: u8 = 0x20;
pub const MAX_STEPS: usize = 64;

impl Macro {
    pub fn empty(slot: u8) -> Macro { Macro { slot, run_key: UNBOUND, enabled: false, p8: 0, p9: 0, steps: Vec::new() } }

    pub fn parse(rec: &[u8]) -> Result<Macro, String> {
        if rec.len() < 10 { return Err("macro record too short".into()); }
        let len = u16::from_be_bytes([rec[2], rec[3]]) as usize;
        if len < 10 || len > rec.len() || (len - 10) % 10 != 0 { return Err(format!("macro record length {len}")); }
        if crc16(&rec[2..len]) != u16::from_be_bytes([rec[0], rec[1]]) { return Err("macro record CRC".into()); }
        let steps = rec[10..len].chunks(10).map(|s| Step {
            ms: ((s[1] as u16) << 4 | (s[0] >> 4) as u16) * 8,
            keys: u32::from_be_bytes([s[2], s[3], s[4], s[5]]),
            analog: [s[6] as i8, s[7] as i8, s[8] as i8, s[9] as i8],
            marker: s[0] & 1 != 0,
        }).collect();
        Ok(Macro { slot: rec[5], run_key: rec[6], enabled: rec[7] != 0, p8: rec[8], p9: rec[9], steps })
    }

    /// The record (CRC and length included).
    pub fn record(&self) -> Vec<u8> {
        let mut r = vec![0, 0, 0, 0, 0, self.slot, self.run_key, self.enabled as u8, self.p8, self.p9];
        for s in self.steps.iter().take(MAX_STEPS) {
            let t = (s.ms / 8).min(0xFFF);
            r.push(((t & 0xF) as u8) << 4 | s.marker as u8);
            r.push((t >> 4) as u8);
            r.extend_from_slice(&s.keys.to_be_bytes());
            r.extend(s.analog.iter().map(|a| *a as u8));
        }
        let n = r.len() as u16;
        r[2..4].copy_from_slice(&n.to_be_bytes());
        let c = crc16(&r[2..]);
        r[..2].copy_from_slice(&c.to_be_bytes());
        r
    }
}

/// Steps as text: "A 128, 8, B+X 200" (keys held for ms; a bare number is a pause). None when a step
/// moves a stick (those are kept, not edited as text).
pub fn steps_text(steps: &[Step]) -> Option<String> {
    let mut out = Vec::new();
    for s in steps {
        if s.analog != [0; 4] { return None; }
        let keys: Vec<String> = (0..32u8).filter(|b| s.keys & (1 << b) != 0).map(slot_name).collect();
        out.push(if keys.is_empty() { s.ms.to_string() } else { format!("{} {}", keys.join("+"), s.ms) });
    }
    Some(out.join(", "))
}

/// Parses `steps_text`'s form. Times are rounded to 8 ms (the controller's unit).
pub fn parse_steps(text: &str) -> Result<Vec<Step>, String> {
    let mut out = Vec::new();
    for part in text.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let toks: Vec<&str> = part.split(|c: char| c.is_whitespace() || c == '+').filter(|t| !t.is_empty()).collect();
        let (last, keys) = toks.split_last().ok_or("empty step")?;
        let num = last.trim_end_matches("ms").trim_end_matches("MS");
        let ms: u32 = num.parse().map_err(|_| format!("\"{part}\": end each step with a time in ms"))?;
        if ms > 32760 { return Err(format!("\"{part}\": at most 32760 ms")); }
        let mut bits = 0u32;
        for k in keys {
            let slot = SLOTS.iter().find(|(_, n)| n.eq_ignore_ascii_case(k)).map(|s| s.0).ok_or_else(|| format!("unknown button \"{k}\" (A B X Y LB RB LT RT View Menu L3 R3 Up Down Left Right)"))?;
            if slot >= 23 { return Err(format!("{k} cannot be a macro step")); }
            bits |= 1 << slot;
        }
        out.push(Step { ms: ((ms + 4) / 8 * 8) as u16, keys: bits, analog: [0; 4], marker: false });
    }
    if out.len() > MAX_STEPS { return Err(format!("at most {MAX_STEPS} steps")); }
    Ok(out)
}

/// Everything Glance reads from a controller.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Raw profile blob (CRC, length, fields).
    pub profile: Vec<u8>,
    pub macros: Vec<Macro>,
    /// Polling rate in Hz, when the controller answers F6.
    pub rate: Option<u16>,
    /// Active on-board configuration (D4), when the controller answers: D6 / D7 work on it.
    pub active: Option<u8>,
}

impl Config {
    pub fn editable(&self) -> bool { self.profile.len() == PROFILE_LEN }
    pub fn map(&self, slot: u8) -> Map {
        let o = KEYMAP + 4 * slot as usize;
        if slot >= 32 || self.profile.len() < o + 4 { return Map::Default; }
        Map::decode([self.profile[o], self.profile[o + 1], self.profile[o + 2], self.profile[o + 3]])
    }
    pub fn set_map(&mut self, slot: u8, m: Map) {
        let o = KEYMAP + 4 * slot as usize;
        if slot < 32 && self.profile.len() >= o + 4 { self.profile[o..o + 4].copy_from_slice(&m.encode()); }
    }
    pub fn turbo(&self) -> u32 { if self.profile.len() < TURBO + 4 { 0 } else { u32::from_be_bytes(self.profile[TURBO..TURBO + 4].try_into().unwrap()) } }
    pub fn set_turbo(&mut self, mask: u32) { if self.profile.len() >= TURBO + 4 { self.profile[TURBO..TURBO + 4].copy_from_slice(&mask.to_be_bytes()); } }
    /// 0 = 5, 1 = 10, 2 = 20 presses per second.
    pub fn turbo_speed(&self) -> u8 { self.profile.get(TURBO_SPEED).copied().unwrap_or(0) }
    pub fn set_turbo_speed(&mut self, v: u8) { if let Some(b) = self.profile.get_mut(TURBO_SPEED) { *b = v.min(2); } }
    /// The macro a back button plays (enabled and bound to it).
    pub fn macro_on(&self, run_key: u8) -> Option<&Macro> { self.macros.iter().find(|m| m.enabled && m.run_key == run_key && !m.steps.is_empty()) }
}

pub fn crc16(b: &[u8]) -> u16 {
    let mut c: u16 = 0xFFFF;
    for x in b {
        c ^= *x as u16;
        for _ in 0..8 { c = if c & 1 != 0 { (c >> 1) ^ 0xA001 } else { c >> 1 }; }
    }
    c
}

/// Seals a profile blob: length and CRC.
pub fn seal(p: &mut [u8]) {
    let n = p.len() as u16;
    p[2..4].copy_from_slice(&n.to_be_bytes());
    let c = crc16(&p[2..]);
    p[..2].copy_from_slice(&c.to_be_bytes());
}

fn sum(b: &[u8]) -> u8 { b.iter().fold(0u8, |a, x| a.wrapping_add(*x)) }

pub fn short(cmd: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![0xA5, (payload.len() + 4) as u8, cmd];
    f.extend_from_slice(payload);
    f.push(sum(&f));
    f
}

/// Long frames carrying `blob` for op `op`.
pub fn long_frames(op: u8, blob: &[u8]) -> Vec<Vec<u8>> {
    blob.chunks(59).enumerate().map(|(i, ch)| {
        let mut f = vec![0xA4, (ch.len() + 5) as u8, op, i as u8 + 1];
        f.extend_from_slice(ch);
        f.push(sum(&f));
        f
    }).collect()
}

fn is_config(c: &Coll) -> bool { c.vid == VID && c.pid == PID && c.page == 0xFF7A && c.usage == 1 && c.out_len >= 64 }

/// One controller at a time: the app's worker and BatteryHub's poll would mix replies.
static LOCK: Mutex<()> = Mutex::new(());

struct Link { d: Dev }

impl Link {
    fn open(path: &[u16]) -> Result<Link, String> {
        let c = crate::hid::enumerate().into_iter().find(|c| c.path == path && is_config(c)).ok_or("controller not connected")?;
        let d = Dev::open(&c).ok_or("cannot open the controller")?;
        d.flush();
        Ok(Link { d })
    }

    fn send(&self, frame: &[u8]) -> bool {
        let mut b = vec![0u8];
        b.extend_from_slice(frame);
        self.d.write(&b)
    }

    /// Next frame (report id stripped) within `ms`, checksum checked.
    fn next(&self, until: Instant) -> Option<Vec<u8>> {
        loop {
            let left = until.checked_duration_since(Instant::now())?;
            let r = self.d.read(left.as_millis().max(1) as u32)?;
            let f = if r.first() == Some(&0) && r.len() > 64 { &r[1..] } else { &r[..] };
            if f.len() < 4 || !(f[0] == 0xA5 || f[0] == 0xA4) { continue; }
            let n = f[1] as usize;
            if n < 4 || n > f.len() || sum(&f[..n - 1]) != f[n - 1] { continue; }
            return Some(f[..n].to_vec());
        }
    }

    /// Short request; the reply payload of the first short frame with the same command.
    fn ask(&self, cmd: u8, payload: &[u8], ms: u64) -> Result<Vec<u8>, String> {
        if !self.send(&short(cmd, payload)) { return Err("controller did not take the request".into()); }
        let until = Instant::now() + Duration::from_millis(ms);
        while let Some(f) = self.next(until) {
            if f[0] == 0xA5 && f[2] == cmd { return Ok(f[3..f.len() - 1].to_vec()); }
            if f[0] == 0xA5 && f[2] == 0xFF && f.get(3) == Some(&cmd) { return Err(format!("controller does not know {cmd:02X}")); }
        }
        Err(format!("no reply to {cmd:02X}"))
    }

    /// Blob sent back as A4 fragments of `op` (or one A5 frame) after request `req`.
    fn blob(&self, req: &[u8], op: u8) -> Result<Vec<u8>, String> {
        if !self.send(req) { return Err("controller did not take the request".into()); }
        let until = Instant::now() + Duration::from_millis(1500);
        let mut out = Vec::new();
        let mut seq = 1u8;
        while let Some(f) = self.next(until) {
            if f[0] == 0xA5 && f[2] == op && out.is_empty() {
                let p = &f[3..f.len() - 1];
                // One short frame: the record, sometimes after the slot number.
                let rec = if p.len() >= 4 && u16::from_be_bytes([p[2], p[3]]) as usize == p.len() { p } else { &p[1.min(p.len())..] };
                return Ok(rec.to_vec());
            }
            if f[0] != 0xA4 || f[2] != op { continue; }
            if f[3] != seq { return Err(format!("fragment {} instead of {seq}", f[3])); }
            out.extend_from_slice(&f[4..f.len() - 1]);
            seq += 1;
            if out.len() >= 4 {
                let want = u16::from_be_bytes([out[2], out[3]]) as usize;
                if want >= 4 && out.len() >= want { out.truncate(want); return Ok(out); }
            }
        }
        Err(format!("incomplete reply to {op:02X} ({} bytes)", out.len()))
    }

    fn put(&self, op: u8, blob: &[u8]) -> Result<(), String> {
        for f in long_frames(op, blob) {
            if !self.send(&f) { return Err("controller did not take the data".into()); }
            std::thread::sleep(Duration::from_millis(8));
        }
        let until = Instant::now() + Duration::from_millis(1500);
        while let Some(f) = self.next(until) {
            if f[0] == 0xA5 && f[2] == op { return if f.get(3) == Some(&0) { Ok(()) } else { Err(format!("controller refused ({:02X?})", &f[3..])) }; }
        }
        Err(format!("no acknowledgement for {op:02X}"))
    }
}

fn read_profile(l: &Link) -> Result<Vec<u8>, String> {
    let p = l.blob(&short(0xD6, &[]), 0xD6)?;
    if crc16(&p[2..]) != u16::from_be_bytes([p[0], p[1]]) { return Err("profile CRC".into()); }
    Ok(p)
}

fn read_macro(l: &Link, slot: u8) -> Result<Macro, String> {
    let r = l.blob(&short(0xD9, &[slot]), 0xD9)?;
    let mut m = Macro::parse(&r)?;
    m.slot = slot;
    Ok(m)
}

/// D4 reply `06 CC LL`: CC = active on-board configuration.
fn active_config(l: &Link) -> Option<u8> { l.ask(0xD4, &[], 400).ok().and_then(|r| (r.len() >= 2).then(|| r[1])) }

/// D5: (CRC, length) of the 4 macro slots as stored now.
fn macro_list(l: &Link) -> Result<Vec<(u16, u16)>, String> {
    let r = l.ask(0xD5, &[], 400)?;
    if r.len() < 16 { return Err("short macro list".into()); }
    Ok(r[..16].chunks(4).map(|c| (u16::from_be_bytes([c[0], c[1]]), u16::from_be_bytes([c[2], c[3]]))).collect())
}

fn rate_hz(code: u8) -> Option<u16> { match code { 0 => Some(1000), 1 => Some(500), 2 => Some(250), 3 => Some(2000), _ => None } }
pub fn rate_code(hz: u16) -> Option<u8> { match hz { 1000 => Some(0), 500 => Some(1), 250 => Some(2), 2000 => Some(3), _ => None } }

/// Controllers connected now (a controller that is off leaves the dongle at 413D:2106: not listed).
pub fn scan() -> Vec<Pad> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for c in crate::hid::enumerate().into_iter().filter(is_config) {
        let Ok(l) = Link::open(&c.path) else { continue };
        let Ok(mode) = l.ask(0xE2, &[], 400) else { continue };
        let model: String = mode.iter().skip(3).take_while(|b| b.is_ascii_graphic()).map(|b| *b as char).collect();
        let cable = l.ask(0xFA, &[], 300).ok().and_then(|r| r.first().copied()) == Some(1);
        let name = if model.contains("GALE") { "BIGBIG WON Gale Hall".to_string() } else if model.is_empty() { "BIGBIG WON controller".to_string() } else { format!("BIGBIG WON {model}") };
        out.push(Pad { key: format!("bigbig:{}", if model.is_empty() { "pad" } else { &model }), name, model, cable, path: c.path.clone() });
    }
    out
}

pub fn read(p: &Pad) -> Result<Config, String> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let l = Link::open(&p.path)?;
    let profile = read_profile(&l)?;
    let mut macros = Vec::new();
    // A slot that cannot be read is an error, not an empty slot (it would be overwritten).
    for s in 0..4u8 { macros.push(read_macro(&l, s).map_err(|e| format!("macro {}: {e}", s + 1))?); }
    let rate = l.ask(0xF6, &[], 400).ok().and_then(|r| r.last().copied()).and_then(rate_hz);
    Ok(Config { profile, macros, rate, active: active_config(&l) })
}

/// Writes what differs between `now` (as read) and `want`, then reads it all back.
pub fn write(p: &Pad, now: &Config, want: &Config) -> Result<Config, String> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let l = Link::open(&p.path)?;
    let mut prof = want.profile.clone();
    if prof.len() != PROFILE_LEN { return Err("this controller's profile layout is not supported".into()); }
    seal(&mut prof);
    // Only from the profile the controller holds now (another app may have changed it).
    let cur = read_profile(&l)?;
    let changed = || "the controller's settings changed since they were read; read them again".to_string();
    if cur != now.profile || active_config(&l) != now.active { return Err(changed()); }
    // Macros recorded on the controller (or saved by another app) since the read are not overwritten.
    let list = macro_list(&l)?;
    for m in &now.macros {
        let r = m.record();
        if list.get(m.slot as usize) != Some(&(u16::from_be_bytes([r[0], r[1]]), r.len() as u16)) { return Err(changed()); }
    }
    // Macros first: the save command (0E) the official tool sends after them reloads the stored
    // profile, so a profile written before it is lost (seen on a Gale Hall). D7 persists by itself.
    let mut wrote_macro = false;
    for m in &want.macros {
        if now.macros.iter().find(|o| o.slot == m.slot) == Some(m) { continue; }
        let mut blob = vec![m.slot];
        blob.extend(m.record());
        l.put(0xD8, &blob)?;
        wrote_macro = true;
        std::thread::sleep(Duration::from_millis(60));
    }
    if wrote_macro {
        if !l.send(&short(0x0E, &[0])) { return Err("controller did not take the save command".into()); }
        std::thread::sleep(Duration::from_millis(400));
    }
    if active_config(&l) != now.active { return Err(changed()); }
    if prof != read_profile(&l)? {
        l.put(0xD7, &prof)?;
        std::thread::sleep(Duration::from_millis(150));
        if read_profile(&l)? != prof { return Err("profile did not read back as written".into()); }
    }
    if want.rate != now.rate {
        if let Some(code) = want.rate.and_then(rate_code) { l.ask(0xF6, &[code], 500)?; }
    }
    drop(l);
    drop(_g);
    let back = read(p)?;
    if back.profile != prof { return Err("profile did not read back as written".into()); }
    for m in &want.macros {
        let b = back.macros.iter().find(|x| x.slot == m.slot);
        if b.map(|b| b.record()) != Some(m.record()) { return Err(format!("macro {} did not read back as written", m.slot + 1)); }
    }
    Ok(back)
}

/// Sample for screenshots: the Gale Hall as captured, one macro on M1.
#[doc(hidden)]
pub fn demo() -> (Pad, Config) {
    let mut profile = vec![0u8; PROFILE_LEN];
    profile[4..9].copy_from_slice(&[0, 2, 2, 2, 2]);
    profile[0x0C] = 0x66;
    seal(&mut profile);
    let a = Step { ms: 128, keys: 1, analog: [0; 4], marker: false };
    let gap = Step { ms: 8, keys: 0, analog: [0; 4], marker: false };
    let b = Step { ms: 200, keys: 2, analog: [0; 4], marker: false };
    let mut macros = vec![Macro { slot: 0, run_key: 0x17, enabled: true, p8: 0, p9: 0x0C, steps: vec![a, gap, b, Step { ms: 96, ..gap }] }];
    for s in 1..4 { macros.push(Macro::empty(s)); }
    let mut c = Config { profile, macros, rate: Some(1000), active: Some(0) };
    c.set_map(24, Map::Button(3));
    c.set_turbo(1 << 9);
    (Pad { key: "bigbig:demo".into(), name: "BIGBIG WON Gale Hall".into(), model: "demo".into(), cable: false, path: vec![0] }, c)
}

/// Raw access for the probe example.
#[doc(hidden)]
pub fn probe(p: &Pad, cmds: &[u8]) -> Vec<(u8, Result<Vec<u8>, String>)> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(l) = Link::open(&p.path) else { return vec![] };
    cmds.iter().map(|c| (*c, l.ask(*c, &[], 400))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> { s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect() }

    #[test]
    fn frames_match_capture() {
        assert_eq!(short(0x04, &[]), hex("a5 04 04 ad"));
        assert_eq!(short(0xD6, &[]), hex("a5 04 d6 7f"));
        assert_eq!(short(0x0E, &[0]), hex("a5 05 0e 00 b8"));
    }

    #[test]
    fn macro_record_matches_official_tool() {
        // "test" on M1: A 128 ms, 8 ms, B 200 ms, 96 ms; written by BIGBIG WON Assistants.
        let frame = hex("a4 38 d8 01 00 38 3c 00 32 00 00 17 01 00 0c 00 01 00 00 00 01 00 00 00 00 10 00 00 00 00 00 00 00 00 00 90 01 00 00 00 02 00 00 00 00 c0 00 00 00 00 00 00 00 00 00 e4");
        let rec = &frame[5..frame.len() - 1];
        let m = Macro::parse(rec).unwrap();
        assert_eq!((m.slot, m.run_key, m.enabled, m.p9), (0, 0x17, true, 0x0C));
        assert_eq!(m.steps.iter().map(|s| (s.ms, s.keys)).collect::<Vec<_>>(), vec![(128, 1), (8, 0), (200, 2), (96, 0)]);
        assert_eq!(m.record(), rec);
        let mut blob = vec![0u8];
        blob.extend(m.record());
        assert_eq!(long_frames(0xD8, &blob), vec![frame]);
        // A disabled one on M4 (slot 3).
        let f2 = hex("a4 24 d8 01 03 c3 ed 00 1e 00 03 1a 00 00 0c 90 01 00 00 00 00 00 00 00 00 c0 00 00 00 00 00 00 00 00 00 ec");
        let m2 = Macro::parse(&f2[5..f2.len() - 1]).unwrap();
        assert_eq!((m2.slot, m2.run_key, m2.enabled), (3, 0x1A, false));
        assert_eq!(m2.record(), &f2[5..f2.len() - 1]);
    }

    #[test]
    fn profile_as_read_from_gale_hall() {
        let frames = [
            "a4 40 d6 01 03 88 01 18 00 02 02 02 02 00 00 00 66 00 01 20 0c 00 1e 1e 46 46 55 64 01 20 0c 00 1e 1e 46 46 55 64 01 20 0c 00 1e 1e 46 46 55 64 01 20 0c 00 1e 1e 46 46 55 64 01 20 0c 00 1e d0",
            "a4 40 d6 02 1e 46 46 55 64 01 20 0c 00 1e 1e 46 46 55 64 00 00 00 00 00 00 00 20 20 00 00 00 00 0a 3c 3c 2a 00 00 00 00 0a 3c 3c 2a 00 00 00 00 0a 3c 3c 2a 00 00 00 00 00 00 00 00 00 00 00 11",
            "a4 40 d6 03 00 00 00 00 00 00 32 32 00 00 ff ff ff ff 33 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 50",
            "a4 40 d6 04 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 be",
            "a4 31 d6 05 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 b0",
        ];
        let mut blob = Vec::new();
        for f in frames { let f = hex(f); blob.extend_from_slice(&f[4..f.len() - 1]); }
        assert_eq!(blob.len(), PROFILE_LEN);
        assert_eq!(crc16(&blob[2..]), 0x0388);
        let mut sealed = blob.clone();
        seal(&mut sealed);
        assert_eq!(sealed, blob);
        let frames2: Vec<Vec<u8>> = long_frames(0xD6, &blob);
        for (a, b) in frames2.iter().zip(frames.iter()) { assert_eq!(a, &hex(b)); }
        let c = Config { profile: blob, macros: vec![], rate: None, active: None };
        assert!(c.editable());
        assert_eq!(c.map(23), Map::Default);
        assert_eq!(c.turbo(), 0);
    }

    #[test]
    fn steps_as_text() {
        let (_, c) = demo();
        assert_eq!(steps_text(&c.macros[0].steps).unwrap(), "A 128, 8, B 200, 96");
        assert_eq!(parse_steps("A 128, 8, B 200, 96").unwrap(), c.macros[0].steps);
        let s = parse_steps("a+x 100ms; up 30").unwrap();
        assert_eq!((s[0].keys, s[0].ms, s[1].keys, s[1].ms), (1 | 1 << 3, 104, 1 << 16, 32));
        assert!(parse_steps("A").is_err());
        assert!(parse_steps("Q 100").is_err());
        assert!(parse_steps("M1 100").is_err());
        assert_eq!(parse_steps("").unwrap(), vec![]);
    }

    #[test]
    fn map_entries_round_trip() {
        for e in [[0, 0, 0, 0], [1, 0xFF, 0, 0], [1, 3, 0, 0], [2, 1, 0x06, 0], [7, 1, 2, 3]] { assert_eq!(Map::decode(e).encode(), e); }
        assert_eq!(Map::decode([1, 1, 0, 0]), Map::Button(1));
    }
}

