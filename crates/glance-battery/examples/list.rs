fn main() {
    let devices = glance_battery::poll();
    glance_battery::shutdown();

    if devices.is_empty() {
        println!("BatteryHub returned no devices.");
    }

    for device in devices {
        let battery = match device.percent {
            Some(percent) => format!("{percent}%"),
            None => device.level_text.unwrap_or_else(|| "unknown".into()),
        };
        println!(
            "{} ({:?}) | battery: {} | charging: {} | asleep: {} | via: {}",
            device.name, device.kind, battery, device.charging, device.asleep, device.via
        );
    }
}
