//! Makes Back / Forward plain buttons in every onboard profile of an ATK / VXE mouse, reads back,
//! and returns to the profile that was active. cargo run -p glance-mouse --example atk_side_buttons
fn main() {
    let m = glance_mouse::scan().into_iter().find(|m| m.family == glance_mouse::Family::Atk).expect("no ATK mouse");
    let start = glance_mouse::status(&m).profile.unwrap_or(0);
    println!("{} on profile {}", m.name, start + 1);
    for p in 0..m.caps.profiles {
        glance_mouse::select_profile(&m, p).expect("select");
        let mut s = glance_mouse::read(&m).expect("read");
        let before = s.std_buttons;
        s.std_buttons = true;
        let r = if before { Ok(()) } else { glance_mouse::write(&m, &s) };
        let after = glance_mouse::read(&m).map(|s| s.std_buttons);
        println!("profile {}: plain side buttons before {before}, write {r:?}, after {after:?}", p + 1);
    }
    glance_mouse::select_profile(&m, start).expect("restore profile");
    println!("back on profile {}", glance_mouse::status(&m).profile.map(|p| p + 1).unwrap_or(0));
}
