// Read-only: what Glance sees of Akko keyboards.
fn main() {
    for k in glance_mouse::scan_keyboards() {
        println!("{} [{}] fw {} light {:?}", k.name, k.key, k.firmware, glance_mouse::akko::read_light(&k));
    }
}
