use std::time::Duration;

use glance_sensors::Sensors;

fn reading(value: Option<f32>, unit: &str) -> String {
    value.map_or_else(|| "n/a".into(), |value| format!("{value:.2}{unit}"))
}

fn main() {
    let mut sensors = Sensors::new();
    // Prime the delta-based CPU counters before printing the first sample.
    let _ = sensors.cpu_load();
    for sample in 1..=5 {
        std::thread::sleep(Duration::from_secs(1));
        let load = reading(sensors.cpu_load(), "%");
        let ram = sensors.memory().map_or_else(
            || "n/a".into(),
            |ram| {
                format!(
                    "{} / {} bytes, installed {} bytes",
                    ram.used_bytes, ram.total_bytes, ram.installed_bytes
                )
            },
        );
        let cpu_temp = reading(sensors.cpu_temp(), " C");
        let cpu_source = sensors.cpu_temp_source();
        let gpu_temp = reading(sensors.gpu_temp(), " C");
        let gpu_source = sensors.gpu_temp_source();
        println!("{sample}: CPU {load} | RAM {ram} | CPU temp {cpu_temp} ({cpu_source:?}) | GPU temp {gpu_temp} ({gpu_source:?})");
    }
}
