//! Write test on a BIGBIG WON controller: backs up the profile and macros, maps M4 to A and changes
//! macro slot 4 (kept disabled), reads back, then restores the original and checks it.
//!   cargo run -p glance-mouse --example bigbig_write_test -- <backup dir>
use glance_mouse::bigbig::{self, Map, Step};

fn main() {
    let dir = std::env::args().nth(1).expect("backup dir");
    let p = bigbig::scan().into_iter().next().expect("no controller");
    let orig = bigbig::read(&p).expect("read");
    std::fs::write(format!("{dir}/profile.bin"), &orig.profile).unwrap();
    for m in &orig.macros { std::fs::write(format!("{dir}/macro{}.bin", m.slot), m.record()).unwrap(); }
    assert!(orig.macros.iter().all(|m| bigbig::Macro::parse(&m.record()).as_ref() == Ok(m)), "records do not round-trip");
    let mut want = orig.clone();
    want.set_map(26, Map::Button(0));
    want.macros[3].steps = vec![Step { ms: 80, keys: 1 << 3, analog: [0; 4], marker: false }, Step { ms: 96, keys: 0, analog: [0; 4], marker: false }];
    let back = bigbig::write(&p, &orig, &want).expect("write");
    println!("written: M4 -> {:?}, macro 4 {:?}", back.map(26), back.macros[3].steps.iter().map(|s| (s.ms, s.keys)).collect::<Vec<_>>());
    let mut restore = orig.clone();
    restore.profile = orig.profile.clone();
    let fin = bigbig::write(&p, &back, &restore).expect("restore");
    println!("restored: profile same = {}, macros same = {}", fin.profile == orig.profile, fin.macros == orig.macros);
}
