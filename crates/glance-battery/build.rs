use std::{env, fs, path::PathBuf, thread};

fn main() {
    let upstream = PathBuf::from("../../third_party/batteryhub/src");
    let drivers_dir = upstream.join("drivers");
    println!("cargo:rerun-if-changed={}", upstream.display());
    println!("cargo:rerun-if-changed=cpp");

    let mut drivers: Vec<_> = fs::read_dir(drivers_dir)
        .expect("read BatteryHub driver directory")
        .map(|entry| entry.expect("read BatteryHub driver entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "cpp"))
        // Omit the push-only HID decoders and the Linux-only Zebronics poller.
        .filter(|path| {
            !matches!(
                path.file_name().and_then(|name| name.to_str()),
                Some("event_decoders.cpp" | "logitech_events.cpp" | "zebronics.cpp")
            )
        })
        .collect();
    drivers.sort_unstable();

    let mut sources = vec![
        upstream.join("devices.cpp"),
        upstream.join("hid.cpp"),
        "cpp/batteryhub_stubs.cpp".into(),
        "cpp/glance_shim.cpp".into(),
    ];
    sources.extend(drivers);

    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++17")
        .opt_level(2)
        .warnings(false)
        .flag("-w")
        .define("_WIN32_WINNT", "0x0A00")
        .define("WINVER", "0x0A00")
        .define("UNICODE", None)
        .define("_UNICODE", None)
        .include(upstream)
        .cpp_link_stdlib("stdc++")
        .cpp_link_stdlib_static(true);

    // Use the workspace's locked cc dependencies and bound compiler workers by Cargo's job count.
    let jobs = env::var("NUM_JOBS")
        .ok()
        .and_then(|jobs| jobs.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, sources.len());
    let objects = thread::scope(|scope| {
        let workers: Vec<_> = sources
            .chunks(sources.len().div_ceil(jobs))
            .map(|sources| {
                let mut worker = build.clone();
                scope.spawn(move || worker.files(sources).compile_intermediates())
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("compile BatteryHub sources"))
            .collect::<Vec<_>>()
    });
    build.objects(objects).compile("glance_batteryhub");

    for library in [
        "hid",
        "setupapi",
        "cfgmgr32",
        "advapi32",
        "ole32",
        "runtimeobject",
        "ws2_32",
        "bluetoothapis",
        "uuid",
    ] {
        println!("cargo:rustc-link-lib={library}");
    }
}
