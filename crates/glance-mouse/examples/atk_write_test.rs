//! Hardware check for ATK / VXE writes: change one setting at a time through the public API, read it
//! back, then restore the original settings (also on failure). Close ATK HUB first.
//!   cargo run -p glance-mouse --example atk_write_test
use glance_mouse::{read, scan, status, write, Family, Settings};

fn main() {
    let Some(m) = scan().into_iter().find(|m| m.family == Family::Atk) else { println!("no ATK mouse"); return };
    println!("{} [{}] {:?} rates {:?}", m.name, m.key, m.link, m.caps.rates);
    let orig = read(&m).expect("read");
    println!("original {orig:?}\nstatus {:?}", status(&m));
    let opt = |s: &Settings, k: &str, v: u32| { let mut n = s.clone(); n.options.insert(k.into(), v); n };
    let step = |name: &str, mut f: Box<dyn FnMut(&Settings) -> Settings>| {
        let want = f(&orig);
        let t = std::time::Instant::now();
        let r = write(&m, &want);
        let got = read(&m);
        let ok = r.is_ok() && got.as_ref().map(|g| g.dpi == want.dpi && g.rate == want.rate && g.stage == want.stage
            && g.options == want.options && (want.colors.is_empty() || g.colors == want.colors)).unwrap_or(false);
        println!("{} {name:28} write {:?} in {} ms", if ok { "PASS" } else { "FAIL" }, r, t.elapsed().as_millis());
        if !ok { println!("   want {want:?}\n   got  {got:?}"); }
        let back = write(&m, &orig);
        if back.is_err() { println!("   restore failed: {back:?}"); }
    };
    let dpi0 = orig.dpi[0];
    step("DPI +50", Box::new(move |s| { let mut n = s.clone(); n.dpi[0] = dpi0 + 50; n }));
    let r2 = if orig.rate == 500 { 1000 } else { 500 };
    step("polling", Box::new(move |s| { let mut n = s.clone(); n.rate = r2; n }));
    let lod = orig.options.get("lod").copied();
    if let Some(v) = lod { step("lift-off", Box::new(move |s| opt(s, "lod", if v == 1 { 2 } else { 1 }))); }
    if let Some(v) = orig.options.get("debounce").copied() { step("debounce", Box::new(move |s| opt(s, "debounce", if v == 4 { 2 } else { 4 }))); }
    if let Some(v) = orig.options.get("sleep").copied() { step("sleep", Box::new(move |s| opt(s, "sleep", if v == 600 { 120 } else { 600 }))); }
    if let Some(v) = orig.options.get("motion_sync").copied() { step("motion sync", Box::new(move |s| opt(s, "motion_sync", 1 - v))); }
    if let Some(v) = orig.options.get("angle_snap").copied() { step("angle snap", Box::new(move |s| opt(s, "angle_snap", 1 - v))); }
    if let Some(v) = orig.options.get("led_speed").copied() { step("LED speed", Box::new(move |s| opt(s, "led_speed", (v + 1) % 3))); }
    if !orig.colors.is_empty() {
        step("stage colour", Box::new(|s| { let mut n = s.clone(); n.colors[0] = if n.colors[0] == 0xFF0000 { 0x0000FF } else { 0xFF0000 }; n }));
    }
    step("add a DPI stage", Box::new(move |s| { let mut n = s.clone(); n.dpi.push(1600); if !n.colors.is_empty() { n.colors.push(0x00FFFF); } n }));
    let home = status(&m).profile.unwrap_or(0);
    for p in (0..m.caps.profiles).filter(|p| *p != home) {
        let r = glance_mouse::select_profile(&m, p);
        let now = status(&m).profile;
        println!("{} profile {} -> {:?} now {:?} dpi {:?}", if r.is_ok() && now == Some(p) { "PASS" } else { "FAIL" },
            p + 1, r, now.map(|x| x + 1), read(&m).map(|s| s.dpi));
    }
    let r = glance_mouse::select_profile(&m, home);
    println!("back to profile {}: {:?} now {:?}", home + 1, r, status(&m).profile.map(|x| x + 1));
    let fin = read(&m);
    println!("restored equal to original: {}", fin.as_ref().map(|f| *f == orig).unwrap_or(false));
    if let Ok(f) = fin { if f != orig { println!("   now {f:?}"); } }
}
