# glance-battery

This Windows x64 crate uses the vendored BatteryHub drivers (GPL-3.0) to poll peripheral batteries.
See [UPSTREAM_COMMIT.txt](../../third_party/batteryhub/UPSTREAM_COMMIT.txt) for the vendored revision.
Call `poll()` from a worker thread and call `shutdown()` before exit to release BatteryHub sessions.

## Native build

- BatteryHub's `src/devices.cpp` supplies `PollAllDevices()` and `ShutdownDevices()`. Its
  `src/hid.cpp` supplies HID enumeration and I/O.
- The build compiles all `src/drivers/*.cpp` translation units except `event_decoders.cpp` and
  `logitech_events.cpp`, which serve BatteryHub's separate HID notification listener, and
  `zebronics.cpp`, which is called by the Linux poller.
- `cpp/glance_shim.cpp` serializes every field in Glance's device contract. It reuses BatteryHub's
  UTF-8 conversion, JSON escaping, and existing kind names, with additional names for microphones
  and speakers. The Rust wrapper owns the returned buffer and serializes calls into BatteryHub.
- `cpp/batteryhub_stubs.cpp` supplies an empty `battery_history::KeysAtStartup()` and an empty
  `report::DumpExtras()`. This keeps polling independent of the history database and the support
  report UI. AULA receivers that rely on startup history for an asleep placeholder have no saved
  reading to consult in Glance.

`cc` compiles the native code with MinGW g++, C++17, and `-O2`. The build limits concurrent C++
compilers to Cargo's `NUM_JOBS` and uses the workspace's existing locked dependencies. It links
`libstdc++` statically and uses Windows libraries for HID, device setup, registry access, COM,
WinRT, Bluetooth and sockets.

Run these commands from the workspace root using Git Bash and the Rust GNU toolchain described in
[ARCHITECTURE.md](../../ARCHITECTURE.md).

```sh
source scripts/env.sh
export CARGO_TARGET_DIR=target/w-battery
cargo build -p glance-battery --release
cargo test -p glance-battery
cargo run -p glance-battery --example list --release
```

`poll()` returns an empty list when the native shim fails or its JSON cannot be decoded. Devices
may still be listed with an unknown percentage when BatteryHub detects them without a battery
reading.

## Updating BatteryHub

1. Update the vendored upstream files and record the new revision in `UPSTREAM_COMMIT.txt`. Retain
   the upstream license and notices.
2. Review changes to `PollAllDevices()`, `ShutdownDevices()`, `DeviceStatus`, and the JSON helper
   header. Check that new driver helpers are included, dependencies are linked, and the stubs
   still match the upstream declarations. Update the shim and Rust decoder together if the
   mappings change. Preserve the public Rust contract.
3. Run the build, parser tests, and list example above. Verify readings with available hardware
   and check that the executable has no MinGW C++ runtime DLL dependency.
