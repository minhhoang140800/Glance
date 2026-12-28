//! Battery levels of wireless peripherals, read by the BatteryHub drivers (third_party/batteryhub, GPL-3.0).
//! CONTRACT (used by the app, keep stable):

use serde::Deserialize;
use std::ffi::{c_char, CStr};
use std::ptr::NonNull;
use std::sync::Mutex;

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
pub fn poll() -> Vec<Device> {
    let _guard = DRIVER_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    // SAFETY: The driver lock serializes all calls into BatteryHub.
    let Some(json) = NonNull::new(unsafe { glance_bh_poll_json() }).map(PollJson) else {
        return Vec::new();
    };
    // SAFETY: The shim returns an owned, NUL-terminated string valid until PollJson is dropped.
    let bytes = unsafe { CStr::from_ptr(json.0.as_ptr()) }.to_bytes();
    parse_devices(bytes).unwrap_or_default()
}

/// Releases background driver sessions before exit.
pub fn shutdown() {
    let _guard = DRIVER_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    // SAFETY: No poll or other shutdown can use BatteryHub while the lock is held.
    unsafe { glance_bh_shutdown() };
}

static DRIVER_LOCK: Mutex<()> = Mutex::new(());

/// Runs `f` while no battery poll is talking to devices (other HID users on the same device, such
/// as mouse configuration, call through here so requests and replies do not interleave).
pub fn exclusive<R>(f: impl FnOnce() -> R) -> R {
    let _guard = DRIVER_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    f()
}

/// Diagnostic text (HID collections and raw replies) for controllers that are not read yet.
pub fn probe() -> String {
    let _guard = DRIVER_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    // SAFETY: Same ownership contract as glance_bh_poll_json.
    let Some(text) = NonNull::new(unsafe { glance_bh_probe() }).map(PollJson) else {
        return "probe failed".into();
    };
    // SAFETY: NUL-terminated string owned by `text`.
    unsafe { CStr::from_ptr(text.0.as_ptr()) }.to_string_lossy().into_owned()
}

extern "C" {
    fn glance_bh_probe() -> *mut c_char;
    fn glance_bh_poll_json() -> *mut c_char;
    fn glance_bh_free(json: *mut c_char);
    fn glance_bh_shutdown();
}

struct PollJson(NonNull<c_char>);

impl Drop for PollJson {
    fn drop(&mut self) {
        // SAFETY: This guard owns the allocation returned by the shim and frees it once.
        unsafe { glance_bh_free(self.0.as_ptr()) };
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDevice {
    key: String,
    name: String,
    via: String,
    kind: String,
    percent: i32,
    level_text: String,
    detail: String,
    charging: bool,
    full: bool,
    asleep: bool,
    connected: bool,
    grace_sec: i32,
    unsupported: bool,
}

impl From<RawDevice> for Device {
    fn from(raw: RawDevice) -> Self {
        Self {
            key: raw.key,
            name: raw.name,
            via: raw.via,
            kind: match raw.kind.as_str() {
                "mouse" => Kind::Mouse,
                "keyboard" => Kind::Keyboard,
                "headset" => Kind::Headset,
                "gamepad" => Kind::Gamepad,
                "phone" => Kind::Phone,
                "microphone" => Kind::Microphone,
                "speaker" => Kind::Speaker,
                _ => Kind::Other,
            },
            percent: u8::try_from(raw.percent).ok().filter(|&value| value <= 100),
            level_text: (!raw.level_text.is_empty()).then_some(raw.level_text),
            detail: raw.detail,
            charging: raw.charging,
            full: raw.full,
            asleep: raw.asleep,
            connected: raw.connected,
            grace_sec: u32::try_from(raw.grace_sec).unwrap_or_default(),
            unsupported: raw.unsupported,
        }
    }
}

fn parse_devices(json: &[u8]) -> serde_json::Result<Vec<Device>> {
    let devices: Vec<RawDevice> = serde_json::from_slice(json)?;
    Ok(devices.into_iter().map(Device::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICES: &str = r#"[
        {"key":"bt:01","name":"Tai nghe \"Đỏ\" 🎧","via":"Bluetooth","kind":"headset",
         "percent":100,"levelText":"","detail":"L 100%, R 100%, case 84%",
         "charging":true,"full":true,"asleep":false,"connected":true,
         "graceSec":90,"unsupported":false},
        {"key":"usb:02","name":"Keyboard","via":"2.4 GHz receiver","kind":"keyboard",
         "percent":-1,"levelText":"Low","detail":"","charging":false,"full":false,
         "asleep":true,"connected":false,"graceSec":0,"unsupported":true}
    ]"#;

    #[test]
    fn parses_device_fields_and_unknown_battery_values() {
        let devices = parse_devices(DEVICES.as_bytes()).unwrap();
        assert_eq!(
            devices[0],
            Device {
                key: "bt:01".into(),
                name: "Tai nghe \"Đỏ\" 🎧".into(),
                via: "Bluetooth".into(),
                kind: Kind::Headset,
                percent: Some(100),
                level_text: None,
                detail: "L 100%, R 100%, case 84%".into(),
                charging: true,
                full: true,
                asleep: false,
                connected: true,
                grace_sec: 90,
                unsupported: false,
            }
        );
        assert_eq!(
            devices[1],
            Device {
                key: "usb:02".into(),
                name: "Keyboard".into(),
                via: "2.4 GHz receiver".into(),
                kind: Kind::Keyboard,
                percent: None,
                level_text: Some("Low".into()),
                detail: String::new(),
                charging: false,
                full: false,
                asleep: true,
                connected: false,
                grace_sec: 0,
                unsupported: true,
            }
        );
    }

    #[test]
    fn handles_kind_and_percent_boundaries() {
        for (name, expected) in [
            ("mouse", Kind::Mouse),
            ("keyboard", Kind::Keyboard),
            ("headset", Kind::Headset),
            ("gamepad", Kind::Gamepad),
            ("phone", Kind::Phone),
            ("microphone", Kind::Microphone),
            ("speaker", Kind::Speaker),
            ("other", Kind::Other),
            ("new-kind", Kind::Other),
        ] {
            let json = DEVICES.replace("\"headset\"", &format!("\"{name}\""));
            assert_eq!(parse_devices(json.as_bytes()).unwrap()[0].kind, expected);
        }
        let json = DEVICES
            .replace("\"percent\":100", "\"percent\":0")
            .replace("\"percent\":-1", "\"percent\":101");
        let devices = parse_devices(json.as_bytes()).unwrap();
        assert_eq!(devices[0].percent, Some(0));
        assert_eq!(devices[1].percent, None);
    }

    #[test]
    fn handles_empty_and_rejects_invalid_json() {
        assert_eq!(parse_devices(b"[]").unwrap(), Vec::<Device>::new());
        assert!(parse_devices(b"[").is_err());
        assert!(parse_devices(b"[{}]").is_err());
        let mut invalid_utf8 = DEVICES.as_bytes().to_vec();
        invalid_utf8[DEVICES.find('Đ').unwrap()] = 0xff;
        assert!(parse_devices(&invalid_utf8).is_err());
    }
}
