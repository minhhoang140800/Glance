//! Read-only: asks a 3554:FA09 2.4 GHz receiver for its keyboard's model code (M HUB / BatteryHub
//! aula.cpp command 13 05, the same request BatteryHub sends on every scan).
//!   cargo run -p glance-mouse --example dongle_model
use glance_mouse::hid;
use std::time::{Duration, Instant};

fn main() {
    for c in hid::enumerate().iter().filter(|c| c.vid == 0x3554 && c.pid == 0xFA09 && c.page == 0xFF02 && c.usage == 2 && c.out_len >= 20) {
        let Some(d) = hid::Dev::open(c) else { println!("open failed"); continue };
        let mut req = [0u8; 20];
        req[0] = 0x13; req[1] = 0x05;
        req[19] = req[..19].iter().fold(0u8, |s, b| s.wrapping_add(*b));
        d.flush();
        if !d.write(&req) { println!("write failed"); continue; }
        let end = Instant::now() + Duration::from_millis(2500);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Some(r) = d.read(left.as_millis().max(1) as u32) else { break };
            if r.len() >= 20 && r[0] == 0x13 && r[1] & 0x7F == 0x05 && r[4..19].iter().any(|b| *b != 0) {
                println!("reply {}", r.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "));
                return;
            }
        }
        println!("no reply");
    }
}
