//! One shared data source for the panel, the bar, the tray icon and the alerts.
//! Sampler threads write here and post WM_APP_DATA to the main window when a shown value changes.
use glance_battery::Kind;
use glance_sensors::{Memory, Sensors, TempSource};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceView {
    pub key: String,
    pub name: String,
    pub kind: String,
    pub via: String,
    pub detail: String,
    pub percent: Option<u8>,
    pub level_text: Option<String>,
    pub charging: bool,
    pub full: bool,
    pub asleep: bool,
    pub connected: bool,
    /// The value comes from an earlier poll (device asleep, off or not answering).
    pub stale: bool,
    /// Unix seconds of the last real reading.
    pub read_at: u64,
}

pub fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Mouse => "mouse",
        Kind::Keyboard => "keyboard",
        Kind::Headset => "headset",
        Kind::Gamepad => "gamepad",
        Kind::Phone => "phone",
        Kind::Microphone => "microphone",
        Kind::Speaker => "speaker",
        Kind::Other => "other",
    }
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub cpu: Option<f32>,
    pub ram: Option<Memory>,
    pub cpu_temp: Option<f32>,
    pub cpu_temp_src: Option<TempSource>,
    pub gpu_temp: Option<f32>,
    pub gpu_temp_src: Option<TempSource>,
    pub devices: Vec<DeviceView>,
    /// At least one battery poll finished (before that the device row shows "Scanning").
    pub battery_ready: bool,
    /// Fresh devices from the last poll, for alert evaluation (cleared by the UI thread).
    pub fresh_poll: bool,
}

/// What the UI currently shows, so samplers can slow down or stop.
pub struct Demand {
    pub metrics_visible: AtomicBool,
    /// Bitmask of MetricKind shown anywhere (1 cpu, 2 ram, 4 cpu temp, 8 gpu temp).
    pub metric_mask: AtomicU32,
}

pub struct Shared {
    pub snap: Mutex<Snapshot>,
    pub demand: Demand,
    wake_metrics: (Mutex<bool>, Condvar),
    wake_battery: (Mutex<bool>, Condvar),
    pub quit: AtomicBool,
}

fn lock_unpoison<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub fn new() -> Arc<Shared> {
        let mut snap = Snapshot::default();
        snap.devices = load_device_cache();
        for d in &mut snap.devices { d.stale = true; }
        Arc::new(Shared {
            snap: Mutex::new(snap),
            demand: Demand { metrics_visible: AtomicBool::new(false), metric_mask: AtomicU32::new(0xF) },
            wake_metrics: (Mutex::new(false), Condvar::new()),
            wake_battery: (Mutex::new(false), Condvar::new()),
            quit: AtomicBool::new(false),
        })
    }
    pub fn snapshot(&self) -> Snapshot { lock_unpoison(&self.snap).clone() }
    pub fn set_visible(&self, visible: bool, mask: u32) {
        self.demand.metric_mask.store(mask, Ordering::Relaxed);
        let was = self.demand.metrics_visible.swap(visible, Ordering::Relaxed);
        if visible && !was { Self::kick(&self.wake_metrics); }
    }
    pub fn refresh_battery(&self) { Self::kick(&self.wake_battery); }
    pub fn stop(&self) {
        self.quit.store(true, Ordering::Relaxed);
        Self::kick(&self.wake_metrics);
        Self::kick(&self.wake_battery);
    }
    fn kick(w: &(Mutex<bool>, Condvar)) { *lock_unpoison(&w.0) = true; w.1.notify_all(); }
    /// Sleeps up to `d`, returns early when kicked.
    fn wait(w: &(Mutex<bool>, Condvar), d: Duration) {
        let g = lock_unpoison(&w.0);
        let (mut g, _) = w.1.wait_timeout_while(g, d, |k| !*k).unwrap_or_else(|e| e.into_inner());
        *g = false;
    }
    /// Sleeps up to `d`, returning early only if `quit` becomes true (used to coalesce bursts).
    fn wait_quit(w: &(Mutex<bool>, Condvar), quit: &AtomicBool, d: Duration) {
        let deadline = Instant::now() + d;
        let mut g = lock_unpoison(&w.0);
        while !quit.load(Ordering::Relaxed) {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else { break };
            if rem.is_zero() { break; }
            let (ng, _) = w.1.wait_timeout(g, rem).unwrap_or_else(|e| e.into_inner());
            g = ng;
            *g = false;
        }
    }
}

pub fn now_unix() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

/// Starts the metric and battery threads. `notify` is called (from those threads) after a change.
pub fn start(shared: Arc<Shared>, notify: impl Fn() + Send + Sync + Clone + 'static) {
    let s = shared.clone();
    let n = notify.clone();
    std::thread::Builder::new().name("metrics".into()).spawn(move || metrics_loop(s, n)).ok();
    std::thread::Builder::new().name("battery".into()).spawn(move || battery_loop(shared, notify)).ok();
}

fn round1(v: Option<f32>) -> Option<i32> { v.map(|x| x.round() as i32) }

fn metrics_loop(shared: Arc<Shared>, notify: impl Fn()) {
    let m0 = crate::private_mb();
    let mut sensors = Sensors::new();
    let m1 = crate::private_mb();
    let mut last_ram = Instant::now() - Duration::from_secs(60);
    let mut last_temp = Instant::now() - Duration::from_secs(60);
    // Prime the CPU counter so the first visible sample has a value.
    let _ = sensors.cpu_load();
    let first_gpu = sensors.gpu_temp();
    crate::log(&format!("sensors: new {m0:.1} -> {m1:.1} MB, after first reads {:.1} MB", crate::private_mb()));
    crate::log(&format!("gpu: {} -> {first_gpu:?}", sensors.gpu_info()));
    let mut gpu_logged = first_gpu.is_some();
    {
        let mut s = lock_unpoison(&shared.snap);
        s.cpu_temp_src = Some(sensors.cpu_temp_source());
        s.gpu_temp_src = Some(sensors.gpu_temp_source());
    }
    while !shared.quit.load(Ordering::Relaxed) {
        let visible = shared.demand.metrics_visible.load(Ordering::Relaxed);
        if !visible {
            Shared::wait(&shared.wake_metrics, Duration::from_secs(30));
            continue;
        }
        let mask = shared.demand.metric_mask.load(Ordering::Relaxed);
        let cpu = if mask & 1 != 0 { sensors.cpu_load() } else { None };
        let ram = if mask & 2 != 0 && last_ram.elapsed() >= Duration::from_millis(1900) { last_ram = Instant::now(); Some(sensors.memory()) } else { None };
        let temps = if mask & 12 != 0 && last_temp.elapsed() >= Duration::from_millis(2900) {
            last_temp = Instant::now();
            Some((if mask & 4 != 0 { sensors.cpu_temp() } else { None }, if mask & 8 != 0 { sensors.gpu_temp() } else { None }))
        } else { None };
        let changed = {
            let mut s = lock_unpoison(&shared.snap);
            let before = (round1(s.cpu), s.ram.map(|m| m.used_bytes / 100_000_000), round1(s.cpu_temp), round1(s.gpu_temp));
            if mask & 1 != 0 { s.cpu = cpu.or(s.cpu); }
            if let Some(r) = ram { s.ram = r.or(s.ram); }
            if let Some((c, g)) = temps {
                if g.is_some() != gpu_logged && mask & 8 != 0 {
                    gpu_logged = g.is_some();
                    crate::log(&format!("gpu: {} -> {g:?}", sensors.gpu_info()));
                }
                s.cpu_temp = c;
                s.gpu_temp = g;
                s.cpu_temp_src = Some(sensors.cpu_temp_source());
                s.gpu_temp_src = Some(sensors.gpu_temp_source());
            }
            before != (round1(s.cpu), s.ram.map(|m| m.used_bytes / 100_000_000), round1(s.cpu_temp), round1(s.gpu_temp))
        };
        if changed { notify(); }
        Shared::wait(&shared.wake_metrics, Duration::from_millis(1000));
    }
}

fn battery_loop(shared: Arc<Shared>, notify: impl Fn()) {
    // Let the UI come up first; the first scan can take a few seconds.
    std::thread::sleep(Duration::from_millis(400));
    while !shared.quit.load(Ordering::Relaxed) {
        let before = crate::private_mb();
        let polled = glance_battery::poll();
        crate::log(&format!("battery poll: {} devices, mem {:.1} -> {:.1} MB", polled.len(), before, crate::private_mb()));
        let now = now_unix();
        let to_cache = {
            let mut s = lock_unpoison(&shared.snap);
            let merged = merge(&s.devices, &polled, now);
            let changed = merged != s.devices;
            s.devices = merged;
            s.battery_ready = true;
            s.fresh_poll = true;
            if changed { Some(s.devices.clone()) } else { None }
        };
        if let Some(devices) = to_cache {
            save_device_cache(&devices);
        }
        notify();
        Shared::wait(&shared.wake_battery, Duration::from_secs(60));
        if !shared.quit.load(Ordering::Relaxed) {
            // Coalesce bursts of device-change messages without blocking app shutdown.
            Shared::wait_quit(&shared.wake_battery, &shared.quit, Duration::from_millis(1500));
        }
    }
    glance_battery::shutdown();
}

/// Keeps the last real value of devices that are asleep, off or missing, marked stale.
/// Devices not seen for 14 days are dropped.
pub fn merge(prev: &[DeviceView], polled: &[glance_battery::Device], now: u64) -> Vec<DeviceView> {
    let mut out: Vec<DeviceView> = Vec::new();
    for d in polled.iter().filter(|d| !d.unsupported) {
        let old = prev.iter().find(|p| p.key == d.key);
        let has_value = d.connected && !d.asleep && (d.percent.is_some() || d.level_text.is_some());
        let mut v = DeviceView {
            key: d.key.clone(),
            name: d.name.clone(),
            kind: kind_name(d.kind).into(),
            via: d.via.clone(),
            detail: d.detail.clone(),
            percent: d.percent,
            level_text: d.level_text.clone(),
            charging: d.charging,
            full: d.full,
            asleep: d.asleep,
            connected: d.connected,
            stale: false,
            read_at: now,
        };
        if !has_value {
            if let Some(o) = old {
                v.percent = o.percent;
                v.level_text = o.level_text.clone();
                v.read_at = o.read_at;
                v.charging = false;
            }
            v.stale = true;
        }
        out.push(v);
    }
    for o in prev {
        if !out.iter().any(|v| v.key == o.key) && now.saturating_sub(o.read_at) < 14 * 86400 {
            let mut v = o.clone();
            v.stale = true;
            v.connected = false;
            v.charging = false;
            out.push(v);
        }
    }
    out
}

fn cache_path() -> std::path::PathBuf { crate::config::Config::dir().join("devices.json") }

fn load_device_cache() -> Vec<DeviceView> {
    std::fs::read(cache_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_device_cache(devices: &[DeviceView]) {
    let _ = std::fs::create_dir_all(crate::config::Config::dir());
    if let Ok(b) = serde_json::to_vec(devices) {
        let tmp = cache_path().with_extension("tmp");
        if std::fs::write(&tmp, b).is_ok() { let _ = std::fs::rename(tmp, cache_path()); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glance_battery::Device;

    fn dev(key: &str, p: Option<u8>, asleep: bool, connected: bool) -> Device {
        Device { key: key.into(), name: key.into(), via: "Bluetooth".into(), kind: Kind::Mouse, percent: p, level_text: None,
            detail: String::new(), charging: false, full: false, asleep, connected, grace_sec: 0, unsupported: false }
    }

    #[test]
    fn sleeping_device_keeps_last_value() {
        let a = merge(&[], &[dev("m", Some(80), false, true)], 100);
        assert_eq!(a[0].percent, Some(80));
        assert!(!a[0].stale);
        let b = merge(&a, &[dev("m", None, true, true)], 200);
        assert_eq!(b[0].percent, Some(80));
        assert!(b[0].stale && b[0].asleep);
        assert_eq!(b[0].read_at, 100);
    }

    #[test]
    fn missing_device_is_kept_then_dropped() {
        let a = merge(&[], &[dev("k", Some(50), false, true)], 0);
        let b = merge(&a, &[], 10);
        assert_eq!(b.len(), 1);
        assert!(b[0].stale && !b[0].connected);
        let c = merge(&b, &[], 15 * 86400);
        assert!(c.is_empty());
    }

    #[test]
    fn unsupported_devices_are_not_listed() {
        let mut d = dev("x", None, false, true);
        d.unsupported = true;
        assert!(merge(&[], &[d], 0).is_empty());
    }
}
