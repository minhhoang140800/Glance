//! Battery levels of wireless peripherals, read by the BatteryHub drivers (third_party/batteryhub, GPL-3.0).
//! CONTRACT (used by the app, keep stable):

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind { Mouse, Keyboard, Headset, Gamepad, Phone, Microphone, Speaker, Other }

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// Stable identity across polls (settings, thresholds and the tray choice follow it).
    pub key: String,
    pub name: String,
    /// "2.4 GHz receiver", "Bluetooth", "USB cable", ...
    pub via: String,
    pub kind: Kind,
    /// 0..=100, None when unknown right now.
    pub percent: Option<u8>,
    /// Coarse level when the device has no percentage ("Low", "Full", ...).
    pub level_text: Option<String>,
    /// Extra breakdown, e.g. "L 80%, R 75%, case 40%".
    pub detail: String,
    pub charging: bool,
    pub full: bool,
    /// Receiver answered but the device sleeps: keep the last value.
    pub asleep: bool,
    /// false: receiver present but device switched off.
    pub connected: bool,
    /// Keep showing the last value this many seconds when the device stops answering.
    pub grace_sec: u32,
    /// Seen, but no driver reads its battery.
    pub unsupported: bool,
}

/// Queries every supported device once. Blocking (can take 1-3 s): call from a worker thread.
pub fn poll() -> Vec<Device> { Vec::new() }

/// Releases background driver sessions before exit.
pub fn shutdown() {}
