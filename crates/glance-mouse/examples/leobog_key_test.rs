//! Hardware check of keyboard key maps through the public API the app uses (Leobog Hi75C first):
//! base-layer slot 9 (A) becomes B, is read back, then the original layer is written back.
//! Close LEOBOG ONE first.
//!   cargo run -p glance-mouse --example leobog_key_test
use glance_mouse::akko;

fn main() {
    let Some(k) = glance_mouse::scan_keyboards().into_iter().find(|k| k.key.starts_with("leobog:")) else { println!("no Leobog keyboard"); return };
    println!("{} [{}] lighting from Glance: {}", k.name, k.key, akko::has_lighting(&k));
    let p = akko::profile(&k).unwrap();
    let base = akko::read_layer(&k, p, false).expect("read base");
    let fnl = akko::read_layer(&k, p, true).expect("read Fn");
    println!("base: {} keys, Fn: {} keys, A = {:02X?}", base.iter().filter(|c| **c != [0; 4]).count(), fnl.iter().filter(|c| **c != [0; 4]).count(), base[9]);
    let mut b = base.clone();
    b[9] = [0, 0, 0x05, 0];
    let t = std::time::Instant::now();
    let r = akko::write_layer(&k, p, false, &b);
    let back = akko::read_layer(&k, p, false);
    println!("{} A -> B: {r:?} in {} ms, A now {:02X?}", if r.is_ok() && back.as_ref().map(|x| x[9] == [0, 0, 5, 0]).unwrap_or(false) { "PASS" } else { "FAIL" }, t.elapsed().as_millis(), back.as_ref().map(|x| x[9]));
    let mut c = base.clone();
    c[9] = [0, 0xE0, 0x06, 0]; // Ctrl+C
    let r = akko::write_layer(&k, p, false, &c);
    let back = akko::read_layer(&k, p, false);
    println!("{} A -> Ctrl+C: {r:?}, A now {:02X?}", if r.is_ok() && back.as_ref().map(|x| x[9] == [0, 0xE0, 6, 0]).unwrap_or(false) { "PASS" } else { "FAIL" }, back.as_ref().map(|x| x[9]));
    let mut f = fnl.clone();
    f[9] = [3, 0, 0xE9, 0]; // Fn+A = volume up
    let r = akko::write_layer(&k, p, true, &f);
    let back = akko::read_layer(&k, p, true);
    println!("{} Fn+A -> Volume up: {r:?}", if r.is_ok() && back.as_ref().map(|x| x[9] == [3, 0, 0xE9, 0]).unwrap_or(false) { "PASS" } else { "FAIL" });
    let r1 = akko::write_layer(&k, p, false, &base);
    let r2 = akko::write_layer(&k, p, true, &fnl);
    let ok = akko::read_layer(&k, p, false).map(|x| x == base).unwrap_or(false) && akko::read_layer(&k, p, true).map(|x| x == fnl).unwrap_or(false);
    println!("restored: {r1:?} {r2:?} equal to original: {ok}");
}
