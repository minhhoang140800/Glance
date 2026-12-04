fn main() {
    println!(
        "{:?}",
        glance_update::check_latest(env!("CARGO_PKG_VERSION"))
    );
}
