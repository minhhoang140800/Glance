//! Read-only probe of a Leobog / SinoWealth 258A:010C keyboard (Hi75C Pro = model A3) over its wired
//! vendor collection (interface 1, usage FF00:0001, feature report 06 of 520 bytes).
//! Sends only read requests (command byte with bit 7 set: 0x82 model, 0x83 key map, 0x84 config), each
//! as SET_REPORT followed by GET_REPORT. Never sends report id 05 (bootloader) or any write.
//!   cargo run -p glance-mouse --example leobog_probe [-- --keymap-out file.bin]
use glance_mouse::hid::{self, Dev};
use std::time::Duration;

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ") }

fn read(d: &Dev, header: [u8; 8]) -> Option<Vec<u8>> {
    assert!(header[0] == 0x06 && header[1] & 0x80 != 0, "read requests only");
    std::thread::sleep(Duration::from_millis(40));
    if !d.set_feature(&header) { println!("  set {} failed", hex(&header)); return None; }
    std::thread::sleep(Duration::from_millis(30));
    let r = d.get_feature(0x06)?;
    if r[..2] != header[..2] { println!("  reply does not echo {:02X}: {}", header[1], hex(&r[..16])); return None; }
    Some(r)
}

fn main() {
    let out = std::env::args().skip_while(|a| a != "--keymap-out").nth(1);
    let colls = hid::enumerate();
    let Some(c) = colls.iter().find(|c| c.vid == 0x258A && c.pid == 0x010C && c.interface() == Some(1)
        && c.page == 0xFF00 && c.usage == 1 && c.feat_len == 520) else { println!("no 258A:010C vendor collection (feature 520)"); return };
    let Some(d) = Dev::open(c) else { println!("open failed"); return };
    let Some(m) = read(&d, [0x06, 0x82, 0x01, 0x00, 0x01, 0x00, 0x06, 0x00]) else { println!("model read failed"); return };
    println!("model reply {}", hex(&m[..14]));
    if m[13] != 0xA3 { println!("model {:02X} is not A3 (Hi75C Pro): stop", m[13]); return; }
    if let Some(r) = read(&d, [0x06, 0x84, 0x00, 0x00, 0x01, 0x00, 0x80, 0x00]) {
        println!("config (0x84, 128):");
        for (i, ch) in r[8..8 + 128].chunks(32).enumerate() { println!("  {:3} {}", i * 32, hex(ch)); }
    }
    for page in [0u8, 1, 2] {
        let Some(r) = read(&d, [0x06, 0x83, page, 0x00, 0x01, 0x00, 0x00, 0x02]) else { continue };
        println!("key map (0x83, offset byte 2 = {page}): header {}", hex(&r[..8]));
        for (i, ch) in r[8..].chunks(32).enumerate() {
            if ch.iter().any(|b| *b != 0) { println!("  {:3} {}", 8 + i * 32, hex(ch)); }
        }
        if page == 0 { if let Some(p) = &out { std::fs::write(p, &r).unwrap(); println!("  saved to {p}"); } }
    }
}
