//! Logitech G mice over HID++ 2.0 (LIGHTSPEED receiver or cable).
//! Formats follow Solaar (lib/logitech_receiver/hidpp20.py, settings_templates.py) and libratbag
//! (src/hidpp20.c):
//!   request  [0x11][device index][feature index][fn << 4 | sw id][16 bytes params]
//!   error    [0x11][device index][0xFF][feature index][fn | sw id][code]
//! Features used: 0x0000 root, 0x0005 name, 0x2201 adjustable DPI, 0x8060 report rate,
//! 0x8100 onboard profiles (descriptor, mode, current profile, sector read / write), 0x1000 battery.
//! Onboard profile sector (format 1-3, Solaar OnboardProfile): [0] report rate in ms, [1] default DPI
//! index, [2] shift index, [3..13] five DPI LE16, ... last two bytes CRC-16/CCITT-FALSE (BE) over the
//! rest.
use crate::hid::{Coll, Dev};
use crate::{Caps, DevRef, Family, Link, Mouse, Settings, Status};

const SW: u8 = 0x0A; // our software id (BatteryHub uses 0x0D, G HUB its own)
const VID: u16 = 0x046D;
const LONG_PAGE: u16 = 0xFF00;
const LONG_USAGE: u16 = 0x0002;

// LIGHTSPEED / Unifying receivers: the mouse sits on index 1..6. Anything else is a cabled device (0xFF).
fn is_receiver(pid: u16) -> bool { matches!(pid, 0xC52B | 0xC532 | 0xC534 | 0xC539 | 0xC53A | 0xC53D | 0xC53F | 0xC541 | 0xC545 | 0xC547 | 0xC548 | 0xC54D | 0xC54F) }

pub(crate) struct Hidpp { dev: Dev, idx: u8 }

type FeatKey = (Vec<u16>, u8, u16);
/// Feature indexes per (receiver path, device index, feature id): fixed for a device, and each
/// lookup is a round trip to the mouse. Cleared by `scan`.
static FEATS: std::sync::Mutex<Option<std::collections::HashMap<FeatKey, Option<u8>>>> = std::sync::Mutex::new(None);
/// Mice already switched to onboard mode with Glance's buttons, and the DPI-button value written.
static TAKEN: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> = std::sync::Mutex::new(None);

/// What the button part of a profile looks like, to skip rewriting it when nothing changed.
fn buttons_sig(s: &Settings) -> String { format!("{:?}{:?}", s.dpi_button, s.button_keys) }

impl Hidpp {
    fn open(path: &[u16], idx: u8) -> Option<Hidpp> {
        // The long HID++ collection: 20-byte reports both ways (no enumeration needed).
        let c = Coll { path: path.to_vec(), vid: VID, pid: 0, page: LONG_PAGE, usage: LONG_USAGE, in_len: 20, out_len: 20, feat_len: 0 };
        Some(Hidpp { dev: Dev::open(&c)?, idx })
    }

    fn request(&self, feat: u8, func: u8, params: &[u8], timeout_ms: u32) -> Result<Vec<u8>, String> {
        let mut msg = vec![0u8; 20];
        msg[0] = 0x11;
        msg[1] = self.idx;
        msg[2] = feat;
        msg[3] = (func << 4) | SW;
        for (i, b) in params.iter().take(16).enumerate() { msg[4 + i] = *b; }
        self.dev.flush();
        if !self.dev.write(&msg) { return Err("write failed".into()); }
        let end = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms as u64);
        while std::time::Instant::now() < end {
            let left = end.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
            let Some(r) = self.dev.read(left.max(1)) else { break };
            if r.len() < 7 || (r[0] != 0x11 && r[0] != 0x10) || r[1] != self.idx { continue; }
            if r[2] == feat && r[3] == msg[3] { return Ok(r[4..].to_vec()); }
            if (r[2] == 0xFF || r[2] == 0x8F) && r[3] == feat && r[4] == msg[3] { return Err(format!("HID++ error {:#04x}", r[5])); }
        }
        Err("no answer (mouse asleep or off?)".into())
    }

    fn call(&self, feat: u8, func: u8, params: &[u8]) -> Result<Vec<u8>, String> { self.request(feat, func, params, 600) }

    /// Feature index of `id`, None when the device does not have it.
    fn feature(&self, id: u16) -> Option<u8> {
        let k = (self.dev.coll.path.clone(), self.idx, id);
        if let Some(f) = FEATS.lock().unwrap().as_ref().and_then(|m| m.get(&k)) { return *f; }
        let p = self.request(0, 0, &[(id >> 8) as u8, id as u8], 600).ok()?;
        let f = (p[0] != 0).then_some(p[0]);
        FEATS.lock().unwrap().get_or_insert_with(Default::default).insert(k, f);
        f
    }

    fn ping(&self) -> bool { self.request(0, 1, &[0, 0, 0x5A], 300).map(|p| p.get(2) == Some(&0x5A)).unwrap_or(false) }

    fn name(&self) -> Option<String> {
        let f = self.feature(0x0005)?;
        let n = *self.call(f, 0, &[]).ok()?.first()? as usize;
        let mut s = Vec::new();
        while s.len() < n {
            let p = self.call(f, 1, &[s.len() as u8]).ok()?;
            let take = (n - s.len()).min(16);
            s.extend_from_slice(&p[..take]);
        }
        Some(String::from_utf8_lossy(&s).trim_matches(char::from(0)).trim().to_string())
    }
}

fn open(m: &Mouse) -> Result<Hidpp, String> {
    let DevRef::Hidpp { path, index, .. } = &m.dev else { return Err("not a Logitech mouse".into()) };
    Hidpp::open(path, *index).ok_or_else(|| "cannot open the receiver".into())
}

fn slug(name: &str) -> String {
    let s: String = name.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    s.trim_matches('-').to_string()
}

fn dpi_caps(h: &Hidpp, f: u8) -> (u32, u32, u32) {
    // getSensorDpiList: BE16 entries; 0xE000|step between two entries = a range; 0 ends the list.
    let Ok(p) = h.call(f, 1, &[0]) else { return (200, 12000, 50) };
    let mut vals = Vec::new();
    let mut step = 0;
    for c in p[1..].chunks(2) {
        if c.len() < 2 { break; }
        let v = u16::from_be_bytes([c[0], c[1]]) as u32;
        if v == 0 { break; }
        if v & 0xE000 == 0xE000 { step = v & 0x1FFF; } else { vals.push(v); }
    }
    match (vals.first(), vals.last()) {
        (Some(&a), Some(&b)) => (a, b, if step > 0 { step } else { 50 }),
        _ => (200, 12000, 50),
    }
}

fn rates(h: &Hidpp, f: u8) -> Vec<u16> {
    let Ok(p) = h.call(f, 0, &[]) else { return vec![125, 250, 500, 1000] };
    let mut v: Vec<u16> = (0..8).filter(|i| p[0] & (1 << i) != 0).map(|i| (1000 / (i + 1)) as u16).collect();
    // Endurance mode reports only 8 ms; the four rates come back in Performance mode.
    if v.len() <= 1 { v.extend([125, 250, 500, 1000]); }
    v.sort();
    v.dedup();
    v
}

pub fn scan(colls: &[Coll]) -> Vec<Mouse> {
    *FEATS.lock().unwrap() = None;
    *TAKEN.lock().unwrap() = None;
    let mut out = Vec::new();
    for c in colls.iter().filter(|c| c.vid == VID && c.page == LONG_PAGE && c.usage == LONG_USAGE) {
        let short_path = colls.iter().find(|s| s.vid == VID && s.pid == c.pid && s.page == LONG_PAGE && s.usage == 0x0001 && s.interface() == c.interface()).map(|s| s.path.clone());
        let indices: Vec<u8> = if is_receiver(c.pid) { (1..=6).collect() } else { vec![0xFF] };
        let Some(dev) = Dev::open(c) else { continue };
        let mut h = Hidpp { dev, idx: 0 };
        for idx in indices {
            h.idx = idx;
            if !h.ping() { continue; }
            let Some(fdpi) = h.feature(0x2201) else { continue };
            let name = h.name().unwrap_or_else(|| "Logitech mouse".into());
            let (dpi_min, dpi_max, dpi_step) = dpi_caps(&h, fdpi);
            let rates = h.feature(0x8060).map(|f| rates(&h, f)).unwrap_or_default();
            let onboard = h.feature(0x8100).is_some();
            let caps = Caps { dpi_min, dpi_max, dpi_step, max_stages: if onboard { 5 } else { 1 }, rates, profiles: 1, stage_colors: false, options: Vec::new() };
            out.push(Mouse {
                key: format!("logi:{}", slug(&name)),
                name: if name.starts_with("Logitech") || name.starts_with("G") || name.starts_with("PRO") { name } else { format!("Logitech {name}") },
                family: Family::Logitech,
                link: if idx == 0xFF { Link::Cable } else { Link::Receiver },
                caps,
                dev: DevRef::Hidpp { path: c.path.clone(), index: idx, short_path: short_path.clone() },
            });
        }
    }
    // A mouse on its receiver and on a cable at once: keep one entry (the cable answers faster).
    out.dedup_by(|a, b| a.key == b.key);
    out
}

// ---------------------------------------------------------------- onboard profiles

struct Onboard { f: u8, size: usize, sector: u16 }

fn onboard(h: &Hidpp) -> Result<Onboard, String> {
    let f = h.feature(0x8100).ok_or("no onboard memory")?;
    let d = h.call(f, 0, &[])?;
    let size = u16::from_be_bytes([d[7], d[8]]) as usize;
    if !(32..=1024).contains(&size) { return Err(format!("odd sector size {size}")); }
    // Current profile: fn 4 returns the sector of the active profile.
    let cur = h.call(f, 4, &[])?;
    let mut sector = u16::from_be_bytes([cur[0], cur[1]]);
    if sector == 0 { sector = 1; }
    Ok(Onboard { f, size, sector })
}

fn read_sector(h: &Hidpp, ob: &Onboard, sector: u16) -> Result<Vec<u8>, String> {
    let mut data = vec![0u8; ob.size];
    let mut off = 0usize;
    while off < ob.size {
        // The last chunk is read at size-16 so a read never runs past the sector.
        let at = off.min(ob.size - 16);
        let p = h.call(ob.f, 5, &[(sector >> 8) as u8, sector as u8, (at >> 8) as u8, at as u8])?;
        data[at..at + 16].copy_from_slice(&p[..16]);
        off = at + 16;
    }
    Ok(data)
}

pub(crate) fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 { crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 }; }
    }
    crc
}

fn crc_ok(d: &[u8]) -> bool { let n = d.len(); n > 2 && crc16(&d[..n - 2]) == u16::from_be_bytes([d[n - 2], d[n - 1]]) }

fn write_sector(h: &Hidpp, ob: &Onboard, sector: u16, data: &[u8]) -> Result<(), String> {
    let n = data.len();
    h.call(ob.f, 6, &[(sector >> 8) as u8, sector as u8, 0, 0, (n >> 8) as u8, n as u8])?;
    for c in data.chunks(16) {
        let mut chunk = [0u8; 16];
        chunk[..c.len()].copy_from_slice(c);
        h.call(ob.f, 7, &chunk)?;
    }
    h.call(ob.f, 8, &[])?;
    Ok(())
}

fn parse(d: &[u8]) -> (Vec<u32>, u8, u16) {
    let rate = if d[0] == 0 || d[0] == 0xFF { 1000 } else { (1000 / d[0] as u32) as u16 };
    let mut dpi = Vec::new();
    for i in 0..5 {
        let v = u16::from_le_bytes([d[3 + 2 * i], d[4 + 2 * i]]) as u32;
        if v == 0 || v == 0xFFFF { break; }
        dpi.push(v);
    }
    let stage = if (d[1] as usize) < dpi.len() { d[1] } else { 0 };
    (dpi, stage, rate)
}

// Button order of G mice onboard profiles: left, right, middle, back, forward, then G buttons.
const BTN_NAMES: [(usize, &str, u8); 3] = [(2, "middle", 0x04), (3, "back", 0x08), (4, "forward", 0x10)];

fn usage_name(u: u8) -> Option<String> {
    Some(match u {
        0x04..=0x1D => ((b'A' + u - 0x04) as char).to_string(),
        0x1E..=0x26 => ((b'1' + u - 0x1E) as char).to_string(),
        0x27 => "0".into(), 0x28 => "Enter".into(), 0x29 => "Esc".into(), 0x2A => "Backspace".into(), 0x2B => "Tab".into(), 0x2C => "Space".into(),
        0x3A..=0x45 => format!("F{}", u - 0x39), 0x46 => "PrintScreen".into(), 0x49 => "Insert".into(), 0x4A => "Home".into(), 0x4B => "PageUp".into(),
        0x4C => "Delete".into(), 0x4D => "End".into(), 0x4E => "PageDown".into(), 0x4F => "Right".into(), 0x50 => "Left".into(), 0x51 => "Down".into(), 0x52 => "Up".into(),
        0x68..=0x73 => format!("F{}", u - 0x68 + 13),
        _ => return None,
    })
}

/// Keyboard bindings ([0x80, 0x02, modifiers, usage]) on middle / back / forward, as macro text.
fn bindings(d: &[u8]) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for (i, name) in BTN_NAMES.iter().map(|(i, n, _)| (*i, *n)).chain([(5, "dpi")]) {
        let b = &d[32 + 4 * i..36 + 4 * i];
        if name == "dpi" && b[3] == 0x68 { continue; } // F13: Glance plays this binding itself
        if b[0] != 0x80 || b[1] != 0x02 { continue; }
        let Some(key) = usage_name(b[3]) else { continue };
        let mut t = String::new();
        for (bit, m) in [(0x11u8, "Ctrl+"), (0x22, "Shift+"), (0x44, "Alt+"), (0x88, "Win+")] { if b[2] & bit != 0 { t += m; } }
        out.insert(name.to_string(), t + &key);
    }
    out
}

/// Plain middle / back / forward and the chosen DPI-button action (button 6 of G mice).
fn set_buttons(d: &mut [u8], s: &Settings) {
    if !s.std_buttons { return; }
    for (i, name, mask) in BTN_NAMES {
        let b = match s.button_keys.get(name) { Some((m, u)) => [0x80, 0x02, *m, *u], None => [0x80, 0x01, 0x00, mask] };
        d[32 + 4 * i..36 + 4 * i].copy_from_slice(&b);
    }
    let dpi = match s.dpi_button { None => [0x90, 0x05, 0x00, 0x00], Some((m, u)) => [0x80, 0x02, m, u] };
    d[32 + 4 * 5..36 + 4 * 5].copy_from_slice(&dpi);
}

fn compose(orig: &[u8], s: &Settings) -> Vec<u8> {
    let mut d = orig.to_vec();
    set_buttons(&mut d, s);
    d[0] = (1000 / s.rate.max(125) as u32) as u8;
    d[1] = s.stage.min(s.dpi.len().saturating_sub(1) as u8);
    for i in 0..5 {
        let v = s.dpi.get(i).copied().unwrap_or(0) as u16;
        d[3 + 2 * i..5 + 2 * i].copy_from_slice(&v.to_le_bytes());
    }
    let n = d.len();
    let crc = crc16(&d[..n - 2]);
    d[n - 2..].copy_from_slice(&crc.to_be_bytes());
    d
}

fn backup(key: &str, sector: u16, data: &[u8]) {
    let Some(base) = std::env::var_os("APPDATA") else { return };
    let dir = std::path::Path::new(&base).join("Glance").join("mouse-backup");
    let _ = std::fs::create_dir_all(&dir);
    let p = dir.join(format!("{}-sector{:04X}.bin", key.replace(':', "_"), sector));
    if !p.exists() { let _ = std::fs::write(p, data); }
}

// ---------------------------------------------------------------- contract

pub fn read(m: &Mouse) -> Result<Settings, String> {
    let h = open(m)?;
    let fdpi = h.feature(0x2201).ok_or("no DPI feature")?;
    let live = h.call(fdpi, 2, &[0])?;
    let mut cur = u16::from_be_bytes([live[1], live[2]]) as u32;
    if cur == 0 { cur = u16::from_be_bytes([live[3], live[4]]) as u32; }
    let live_rate = h.feature(0x8060).and_then(|f| h.call(f, 1, &[]).ok()).map(|p| (1000 / p[0].max(1) as u32) as u16);
    let mut s = Settings { dpi: vec![cur], stage: 0, rate: live_rate.unwrap_or(1000), ..Default::default() };
    if let Ok(ob) = onboard(&h) {
        let d = read_sector(&h, &ob, ob.sector)?;
        if crc_ok(&d) {
            let (dpi, stage, rate) = parse(&d);
            s.binds = bindings(&d);
            let b = &d[52..56];
            if b[0] == 0x80 && b[1] == 0x02 { s.dpi_button = Some((b[2], b[3])); }
            if !dpi.is_empty() {
                match dpi.iter().position(|v| *v == cur) {
                    Some(i) => { s.stage = i as u8; s.dpi = dpi; }
                    // Live DPI set by software (G HUB host mode) that is not a stored stage: it is what
                    // the mouse uses now, so it comes first.
                    None if cur > 0 => { let _ = stage; s.dpi = std::iter::once(cur).chain(dpi).take(5).collect(); s.stage = 0; }
                    None => { s.stage = stage; s.dpi = dpi; }
                }
                if live_rate.is_none() { s.rate = rate; }
            }
        }
    }
    Ok(s)
}

pub fn write(m: &Mouse, s: &Settings) -> Result<(), String> {
    if s.dpi.is_empty() { return Err("no DPI stage".into()); }
    let h = open(m)?;
    // DPI and polling first: they take effect at once, the onboard copy follows.
    if let Ok(ob) = onboard(&h) {
        if h.call(ob.f, 2, &[]).map(|p| p[0]).unwrap_or(1) != 1 { h.call(ob.f, 1, &[1])?; }
    }
    live(&h, s)?;
    if let Ok(ob) = onboard(&h) {
        let orig = read_sector(&h, &ob, ob.sector)?;
        if !crc_ok(&orig) { return Err("onboard profile unreadable (bad CRC); not written".into()); }
        let new = compose(&orig, s);
        if new != orig {
            backup(&m.key, ob.sector, &orig);
            write_sector(&h, &ob, ob.sector, &new)?;
            let back = read_sector(&h, &ob, ob.sector)?;
            if back != new { return Err("onboard profile did not read back as written".into()); }
            // Reload the profile so the new stages and buttons take effect now (it resets the
            // live DPI to the default stage, so the live values go again).
            let _ = h.call(ob.f, 3, &[(ob.sector >> 8) as u8, ob.sector as u8]);
            if s.std_buttons { TAKEN.lock().unwrap().get_or_insert_with(Default::default).insert(m.key.clone(), buttons_sig(s)); }
            return live(&h, s);
        }
    }
    Ok(())
}

/// Onboard mode (the mouse uses its stored profile and buttons; host mode is G HUB's) and, when
/// asked, plain middle / back / forward buttons in that profile (written once).
fn take_over(h: &Hidpp, key: &str, s: &Settings) -> Result<(), String> {
    if s.std_buttons && TAKEN.lock().unwrap().as_ref().and_then(|m| m.get(key)) == Some(&buttons_sig(s)) { return Ok(()); }
    let Ok(ob) = onboard(h) else { return Ok(()) };
    if h.call(ob.f, 2, &[]).map(|p| p[0]).unwrap_or(1) != 1 { h.call(ob.f, 1, &[1])?; }
    if s.std_buttons {
        let orig = read_sector(h, &ob, ob.sector)?;
        if !crc_ok(&orig) { return Ok(()); }
        let mut d = orig.clone();
        set_buttons(&mut d, s);
        if d != orig {
            let n = d.len();
            let crc = crc16(&d[..n - 2]);
            d[n - 2..].copy_from_slice(&crc.to_be_bytes());
            backup(key, ob.sector, &orig);
            write_sector(h, &ob, ob.sector, &d)?;
            let _ = h.call(ob.f, 3, &[(ob.sector >> 8) as u8, ob.sector as u8]);
        }
    }
    if s.std_buttons { TAKEN.lock().unwrap().get_or_insert_with(Default::default).insert(key.to_string(), buttons_sig(s)); }
    Ok(())
}

fn live(h: &Hidpp, s: &Settings) -> Result<(), String> {
    let dpi = *s.dpi.get(s.stage as usize).or(s.dpi.first()).ok_or("no DPI stage")?;
    let fdpi = h.feature(0x2201).ok_or("no DPI feature")?;
    h.call(fdpi, 3, &[0, (dpi >> 8) as u8, dpi as u8])?;
    if let Some(f) = h.feature(0x8060) {
        let ms = (1000 / s.rate.max(125) as u32) as u8;
        let now = h.call(f, 1, &[]).map(|p| p[0]).unwrap_or(0);
        if now != ms { h.call(f, 2, &[ms])?; }
    }
    Ok(())
}

pub fn apply_live(m: &Mouse, s: &Settings) -> Result<(), String> {
    let h = open(m)?;
    take_over(&h, &m.key, s)?;
    live(&h, s)
}

pub fn select_profile(_m: &Mouse, _i: u8) -> Result<(), String> { Err("this mouse keeps one onboard profile".into()) }

pub fn status(m: &Mouse) -> Status {
    let Ok(h) = open(m) else { return Status::default() };
    let mut st = Status { profile: Some(0), ..Default::default() };
    if let Some(f) = h.feature(0x1000) {
        if let Ok(p) = h.call(f, 0, &[]) {
            st.battery = Some(p[0]);
            st.charging = Some(matches!(p[2], 1..=3));
        }
    }
    st
}

pub fn diag_extra(mice: &[Mouse]) -> String {
    let mut s = String::new();
    for m in mice.iter().filter(|m| m.family == Family::Logitech) {
        let Ok(h) = open(m) else { continue };
        s.push_str(&format!("\n[{}] HID++ details\n", m.name));
        for id in [0x0003u16, 0x1000, 0x1001, 0x1004, 0x2201, 0x8060, 0x8061, 0x8070, 0x8090, 0x8100, 0x8110, 0x1B04] {
            s.push_str(&format!("  feature {:04X}: {:?}\n", id, h.feature(id)));
        }
        let Some(f) = h.feature(0x8100) else { continue };
        s.push_str(&format!("  descriptor {:02X?}\n", h.call(f, 0, &[])));
        s.push_str(&format!("  mode {:02X?}\n", h.call(f, 2, &[])));
        s.push_str(&format!("  current profile {:02X?}\n", h.call(f, 4, &[])));
        s.push_str(&format!("  current DPI index {:02X?}\n", h.call(f, 0xB, &[])));
        if let Ok(ob) = onboard(&h) {
            for sector in [0x0000u16, ob.sector, 0x0100, 0x0101] {
                match read_sector(&h, &ob, sector) {
                    Ok(d) => s.push_str(&format!("  sector {:04X} crc_ok={} {:02X?}\n", sector, crc_ok(&d), d)),
                    Err(e) => s.push_str(&format!("  sector {:04X}: {e}\n", sector)),
                }
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_ccitt_false() { assert_eq!(crc16(b"123456789"), 0x29B1); }

    #[test]
    fn compose_keeps_other_bytes_and_fixes_crc() {
        let mut d = vec![0u8; 255];
        d[0] = 1;
        d[3..5].copy_from_slice(&800u16.to_le_bytes());
        d[100] = 0x42;
        let n = d.len();
        let c = crc16(&d[..n - 2]);
        d[n - 2..].copy_from_slice(&c.to_be_bytes());
        let s = Settings { dpi: vec![400, 1600], stage: 1, rate: 500, ..Default::default() };
        let out = compose(&d, &s);
        assert!(crc_ok(&out));
        assert_eq!(out[100], 0x42);
        assert_eq!(parse(&out), (vec![400, 1600], 1, 500));
    }
}

pub fn raw_call(m: &Mouse, feature: u16, func: u8, params: &[u8]) -> Result<Vec<u8>, String> {
    let h = open(m)?;
    let f = h.feature(feature).ok_or("feature absent")?;
    h.call(f, func, params)
}
