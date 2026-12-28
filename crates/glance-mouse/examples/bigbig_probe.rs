//! Read-only probe of BIGBIG WON controllers (413D:2104): identity, profile, macros, polling rate.
//! Sends only read requests (E2, FA, D4, F6 get, D5, D6, D9).
//!   cargo run -p glance-mouse --example bigbig_probe
use glance_mouse::bigbig;

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ") }

fn main() {
    let pads = bigbig::scan();
    println!("controllers: {}", pads.len());
    for p in &pads {
        println!("- {} [{}] cable={}", p.name, p.key, p.cable);
        for (c, r) in bigbig::probe(p, &[0xE2, 0xFA, 0xD4, 0xF6, 0xD5, 0x0B, 0xD3, 0x04]) {
            match r { Ok(v) => println!("  {c:02X} -> {}", hex(&v)), Err(e) => println!("  {c:02X} -> {e}") }
        }
        match bigbig::read(p) {
            Ok(c) => {
                println!("  profile {} bytes, rate {:?}", c.profile.len(), c.rate);
                for (i, ch) in c.profile.chunks(16).enumerate() { if ch.iter().any(|b| *b != 0) { println!("  {:03X} {}", i * 16, hex(ch)); } }
                for (s, n) in bigbig::SLOTS { let m = c.map(*s); if m != bigbig::Map::Default { println!("  map {n} -> {m:?}"); } }
                for m in &c.macros { println!("  macro {} key {:02X} on={} p {:02X} {:02X} steps {:?}", m.slot, m.run_key, m.enabled, m.p8, m.p9, m.steps.iter().map(|s| (s.ms, s.keys, s.analog)).collect::<Vec<_>>()); }
            }
            Err(e) => println!("  read failed: {e}"),
        }
    }
}
