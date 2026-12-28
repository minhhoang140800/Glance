//! Read-only dump of an ATK / VXE (CompX V1) mouse: identity, profile, battery and the EEPROM rows of
//! the working profile. Only commands 0x04 / 0x08 / 0x0e / 0x10 are sent (no write, no profile switch).
//!   cargo run -p glance-mouse --example atk_probe
use glance_mouse::hid::{self, Dev};
use std::time::{Duration, Instant};

fn frame(cmd: u8, addr: u16, len: u8) -> [u8; 17] {
    let mut p = [0u8; 17];
    p[..6].copy_from_slice(&[0x08, cmd, 0, (addr >> 8) as u8, addr as u8, len]);
    p[16] = p[..16].iter().fold(0x55u8, |s, b| s.wrapping_sub(*b));
    p
}

fn ask(d: &Dev, cmd: u8, addr: u16, len: u8) -> Option<Vec<u8>> {
    let req = frame(cmd, addr, len);
    std::thread::sleep(Duration::from_millis(9));
    d.flush();
    if !d.write(&req) { return None; }
    let end = Instant::now() + Duration::from_millis(400);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let raw = d.read((left.as_millis() as u32).max(1))?;
        if raw.len() >= 17 && raw[..2] == req[..2] && (cmd != 0x08 || raw[3..5] == req[3..5]) {
            return Some(raw[..17].to_vec());
        }
    }
    None
}

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ") }

fn main() {
    for c in hid::enumerate() {
        if c.page != 0xFF02 || c.usage != 2 || c.in_len < 17 || c.out_len < 17 { continue; }
        if !matches!(c.vid, 0x3554 | 0x373B) { continue; }
        println!("== {:04X}:{:04X} mi={:?}", c.vid, c.pid, c.interface());
        let Some(d) = Dev::open(&c) else { println!("  open failed"); continue };
        for (name, cmd) in [("identity", 0x10u8), ("profile", 0x0e), ("battery", 0x04)] {
            match ask(&d, cmd, 0, 0) { Some(r) => println!("  {name:8} {}", hex(&r)), None => println!("  {name:8} no reply") }
        }
        for addr in (0u16..0x100).step_by(10) {
            match ask(&d, 0x08, addr, 10) {
                Some(r) => println!("  {addr:#06x}  status {:02X} len {:2}  {}", r[2], r[5], hex(&r[6..16])),
                None => println!("  {addr:#06x}  no reply"),
            }
        }
    }
}
