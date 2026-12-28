//! ATK / VXE Dragonfly R1 family, CompX V1.
//! Wire format, EEPROM map and save sequence adapted from ATK Control (MIT):
//! https://github.com/NasirA1991/atk-control/blob/main/docs/PROTOCOL.md
//! Windows collection and R1 USB IDs cross-checked with BatteryHub's kysona.cpp.
//! Additional wired IDs cross-checked with https://sunnybee.fun/openatk/devices.html.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::hid::{self, Coll, Dev};
use crate::{Caps, DevRef, Family, Link, Mouse, OptKind, OptSpec, Settings, Status};

const REPORT: u8 = 0x08;
const FRAME_SIZE: usize = 17;
const CHECK: u8 = 0x55;
const BATTERY: u8 = 0x04;
const EEPROM_WRITE: u8 = 0x07;
const EEPROM_READ: u8 = 0x08;
const PROFILE: u8 = 0x0e;
const SET_PROFILE: u8 = 0x0f;
const IDENTITY: u8 = 0x10;

const SYSTEM: u16 = 0x0000;
const LOD: u16 = 0x000a;
const DPI: u16 = 0x000c;
const COLOR: u16 = 0x002c;
const LIGHT: u16 = 0x004c;
// UNVERIFIED on R1: optional registers use the R1 Pro CompX map and are probed per link.
const ADVANCED: u16 = 0x00a9;
const SENSOR: u16 = 0x00b5;
const PROFILES: u8 = 4;
const STAGES: u8 = 8;
const RATE_CODES: [(u16, u8); 7] = [
    (125, 0x08),
    (250, 0x04),
    (500, 0x02),
    (1000, 0x01),
    (2000, 0x10),
    (4000, 0x20),
    (8000, 0x40),
];

// Both links can address the same working profile. Serialize whole transactions.
// Remember edits whose commit could not be confirmed so a retry can save an
// already-matching working copy without bouncing the profile on ordinary no-ops.
type PendingBanks = BTreeSet<(Vec<u16>, u16, u8)>;
static IO: Mutex<PendingBanks> = Mutex::new(BTreeSet::new());

#[derive(Clone, Copy)]
struct Model {
    slug: &'static str,
    name: &'static str,
    max_rate: u16,
    max_dpi: u32,
    ultra: bool,
}

fn model(id: u16) -> Option<Model> {
    // UNVERIFIED on R1: model/codec mapping comes from ATK Control's V1 identity catalogue.
    let (slug, name, max_rate, max_dpi) = match id {
        0x020b | 0x020c | 0x027f => ("vxe-r1", "VXE R1", 1000, 26000),
        0x021d | 0x021e => ("vxe-r1-se", "VXE R1 SE", 1000, 18000),
        0x021f | 0x0220 => ("vxe-r1-se-plus", "VXE R1 SE+", 1000, 18000),
        0x0207 | 0x0208 | 0x027d => ("vxe-r1-pro", "VXE R1 Pro", 4000, 26000),
        0x021b | 0x021c | 0x0222 | 0x027e => ("vxe-r1-pro-max", "VXE R1 Pro Max", 4000, 26000),
        _ => return None,
    };
    Some(Model {
        slug,
        name,
        max_rate,
        max_dpi,
        ultra: matches!(id, 0x027d..=0x027f),
    })
}

fn collection(c: &Coll) -> Option<(Link, u16)> {
    if c.page != 0xff02 || c.usage != 2 || c.in_len < 17 || c.out_len < 17 {
        return None;
    }
    // BatteryHub and ATK Control receiver tables. Shared receivers still require an R1 CID/MID.
    match (c.vid, c.pid) {
        (0x3554, 0xf58a | 0xf58e) | (0x373b, 0x1085) => Some((Link::Receiver, 1000)),
        (0x3554, 0xf505 | 0xf58d) | (0x373b, 0x11a9) => Some((Link::Receiver, 4000)),
        (0x373b, 0x1040 | 0x11d9) => Some((Link::Receiver, 8000)),
        (0x3554, 0xf58c | 0xf58f | 0xf506) | (0x373b, 0x1271..=0x1273) => Some((Link::Cable, 1000)),
        _ => None,
    }
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes
        .iter()
        .fold(CHECK, |sum, byte| sum.wrapping_sub(*byte))
}

fn frame(cmd: u8, address: u16, len: u8, data: &[u8]) -> [u8; FRAME_SIZE] {
    let mut packet = [0; FRAME_SIZE];
    let [hi, lo] = address.to_be_bytes();
    packet[..6].copy_from_slice(&[REPORT, cmd, 0, hi, lo, len]);
    packet[6..][..data.len()].copy_from_slice(data);
    packet[16] = checksum(&packet[..16]);
    packet
}

fn reply<'a>(raw: &'a [u8], request: &[u8; FRAME_SIZE]) -> Result<Option<&'a [u8]>, String> {
    if raw.get(..2) != Some(&request[..2]) {
        return Ok(None);
    }
    let packet = raw.get(..FRAME_SIZE).ok_or("Short ATK HID reply")?;
    if checksum(packet) != 0 || packet[5] > 10 {
        return Err("Invalid ATK HID checksum or length".into());
    }
    if request[1] == EEPROM_READ && packet[3..5] != request[3..5] {
        return Ok(None);
    }
    if packet[2] != 0 {
        return Err(format!(
            "ATK command {:#04x} returned status {:#04x}",
            packet[1], packet[2]
        ));
    }
    Ok(Some(&packet[6..6 + packet[5] as usize]))
}

struct MouseIo(Dev);

impl MouseIo {
    fn send(&self, request: &[u8; FRAME_SIZE]) -> Result<(), String> {
        sleep(Duration::from_millis(9));
        self.0.flush();
        if !self.0.write(request) {
            return Err(format!("Could not send ATK command {:#04x}", request[1]));
        }
        Ok(())
    }

    fn exchange(&self, request: &[u8; FRAME_SIZE]) -> Result<Option<Vec<u8>>, String> {
        self.send(request)?;
        let deadline = Instant::now() + Duration::from_millis(400);
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Some(raw) = self.0.read((left.as_millis() as u32).max(1)) else {
                break;
            };
            if let Some(data) = reply(&raw, request)? {
                return Ok(Some(data.to_vec()));
            }
        }
        Ok(None)
    }

    fn query(&self, cmd: u8, address: u16, len: u8) -> Result<Vec<u8>, String> {
        let request = frame(cmd, address, len, &[]);
        for _ in 0..2 {
            if let Some(data) = self.exchange(&request)? {
                return Ok(data);
            }
        }
        Err(format!(
            "ATK command {cmd:#04x} timed out at {address:#06x}"
        ))
    }

    fn data<const N: usize>(&self, address: u16) -> Result<[u8; N], String> {
        let raw = self.query(EEPROM_READ, address, N as u8)?;
        raw.get(..N)
            .and_then(|part| part.try_into().ok())
            .ok_or_else(|| format!("Short ATK register at {address:#06x}"))
    }

    fn identity(&self) -> Result<u16, String> {
        let data = self.query(IDENTITY, 0, 0)?;
        let &[cid, mid, ..] = data.as_slice() else {
            return Err("Short ATK identity".into());
        };
        Ok(u16::from_be_bytes([cid, mid]))
    }

    fn profile(&self) -> Result<u8, String> {
        let data = self.query(PROFILE, 0, 0)?;
        data.first()
            .copied()
            .filter(|slot| *slot < PROFILES)
            .ok_or("Invalid ATK profile".into())
    }

    fn expect_profile(&self, slot: u8) -> Result<(), String> {
        let actual = self.profile()?;
        if actual != slot {
            return Err(format!(
                "Expected ATK profile {}, found {}",
                slot + 1,
                actual + 1
            ));
        }
        Ok(())
    }

    fn switch(&self, slot: u8, settle_ms: u64) -> Result<(), String> {
        let ack = self.exchange(&frame(SET_PROFILE, 0, 1, &[slot]));
        sleep(Duration::from_millis(settle_ms));
        // A lost acknowledgement can still mean the switch succeeded.
        self.expect_profile(slot).map_err(|e| match ack {
            Err(cause) => format!("{cause}. {e}"),
            _ => e,
        })
    }

    fn system(&self) -> Result<System, String> {
        // UNVERIFIED on R1 SE: hrtz reports a separate live rate row on 373B:1085.
        // This reads the CompX profile row also used in ATK Control's SE+ reports.
        let raw = self.data::<10>(SYSTEM)?;
        let rate = rate_from_code(pair_value(&raw[0..2])?).ok_or("Unknown ATK polling code")?;
        let count = pair_value(&raw[2..4])?;
        let stage = pair_value(&raw[4..6])?;
        if count == 0 || count > STAGES || stage >= count {
            return Err("Invalid ATK stage count or active stage".into());
        }
        Ok(System { rate, count, stage })
    }
}

struct System {
    rate: u16,
    count: u8,
    stage: u8,
}

fn pair(value: u8) -> [u8; 2] {
    [value, checksum(&[value])]
}

fn pair_value(raw: &[u8]) -> Result<u8, String> {
    match raw {
        [value, check] if value.wrapping_add(*check) == CHECK => Ok(*value),
        _ => Err("Invalid ATK register checksum".into()),
    }
}

fn rate_from_code(code: u8) -> Option<u16> {
    RATE_CODES
        .iter()
        .find(|entry| entry.1 == code)
        .map(|entry| entry.0)
}

fn rate_code(hz: u16) -> Option<u8> {
    RATE_CODES
        .iter()
        .find(|entry| entry.0 == hz)
        .map(|entry| entry.1)
}

fn decode_dpi(raw: &[u8; 4], ultra: bool) -> Result<(u32, u32), String> {
    // UNVERIFIED on R1 SE: use ATK Control's step-50 interpretation for its
    // classic CompX identities. hrtz documents a PAW3395SE lookup table in HUB.
    if checksum(raw) != 0 || (!ultra && raw[2] & 0x22 != 0) {
        return Err("Invalid ATK DPI record".into());
    }
    let axis = |low: u8, flags: u8| {
        let code = u32::from(low) | (u32::from((flags >> 2) & 3) << 8);
        let base = if !ultra {
            (code + 1) * 50
        } else if flags & 2 == 0 {
            (code + 1) * 10
        } else {
            10050 + code * 50
        };
        base << (flags & 1)
    };
    Ok((axis(raw[0], raw[2] & 0x0f), axis(raw[1], raw[2] >> 4)))
}

fn encode_dpi(dpi: u32, caps: &Caps, ultra: bool) -> Result<[u8; 4], String> {
    if dpi < caps.dpi_min || dpi > caps.dpi_max {
        return Err(format!("ATK DPI {dpi} is outside this mouse's range"));
    }
    let step = if ultra && dpi <= 10000 { 10 } else { 50 };
    if dpi % step != 0 {
        return Err(format!("ATK DPI {dpi} must be a multiple of {step}"));
    }
    let (code, mode) = if ultra && dpi > 10000 {
        ((dpi - 10050) / 50, 2)
    } else {
        (dpi / step - 1, 0)
    };
    let flags = ((code >> 8) as u8) << 2 | mode;
    let data = [code as u8, code as u8, flags | (flags << 4)];
    Ok([data[0], data[1], data[2], checksum(&data)])
}

fn decode_color(raw: &[u8]) -> Result<u32, String> {
    match raw {
        [r, g, b, _] if checksum(raw) == 0 => Ok(u32::from_be_bytes([0, *r, *g, *b])),
        _ => Err("Invalid ATK DPI color record".into()),
    }
}

fn encode_color(value: u32) -> Result<[u8; 4], String> {
    let [hi, r, g, b] = value.to_be_bytes();
    if hi != 0 {
        return Err("ATK DPI color must be RRGGBB".into());
    }
    Ok([r, g, b, checksum(&[r, g, b])])
}

fn read_colors(io: &MouseIo, count: u8) -> Result<Vec<u32>, String> {
    let mut colors = Vec::new();
    for index in (0..count).step_by(2) {
        let raw = io.data::<8>(COLOR + u16::from(index) * 4)?;
        for record in raw.chunks_exact(4).take(usize::from(count - index)) {
            colors.push(decode_color(record)?);
        }
    }
    Ok(colors)
}

fn choices(labels: &[&str], start: u32) -> OptKind {
    OptKind::Choice(
        labels
            .iter()
            .enumerate()
            .map(|(i, label)| (start + i as u32, (*label).to_owned()))
            .collect(),
    )
}

fn spec(id: &str, label: &str, kind: OptKind) -> OptSpec {
    OptSpec {
        id: id.into(),
        label: label.into(),
        kind,
    }
}

const ADVANCED_IDS: [&str; 5] = ["debounce", "motion_sync", "sleep", "angle_snap", "ripple"];
const LIGHT_IDS: [&str; 3] = ["led_effect", "led_brightness", "led_speed"];
const BRIGHTNESS: [u8; 3] = [0x10, 0x80, 0xff];
const SPEED: [u8; 3] = [1, 3, 5];

fn advanced(raw: &[u8; 10], index: usize) -> Result<u32, String> {
    let value = u32::from(pair_value(&raw[index * 2..][..2])?);
    match (index, value) {
        (0, 0..=20) | (1 | 3 | 4, 0..=1) => Ok(value),
        (2, 1..=255) => Ok(value * 10),
        _ => Err(format!("Invalid ATK {}", ADVANCED_IDS[index])),
    }
}

fn sensor(raw: &[u8; 6]) -> Result<u32, String> {
    let enabled = pair_value(&raw[..2])?;
    let delay = pair_value(&raw[2..4])?;
    let mode = pair_value(&raw[4..6])?;
    // The delay byte is 6 from the factory; ATK HUB may store others (120 seen): kept as it is.
    let _ = delay;
    if enabled > 1 || mode > 3 {
        return Err("Unrecognized ATK sensor-mode row".into());
    }
    Ok(u32::from(mode))
}

fn light(raw: &[u8; 8]) -> Result<[u32; 3], String> {
    let value = |index: usize| {
        let bytes = &raw[index..][..2];
        if bytes == [0, 0] && index != 4 {
            Ok(0)
        } else {
            pair_value(bytes)
        }
    };
    let (effect, brightness, speed, enabled) = (value(0)?, value(2)?, value(4)?, value(6)?);
    if effect > 2 || enabled > 1 {
        return Err("Unrecognized ATK DPI lighting row".into());
    }
    Ok([
        if enabled == 1 { u32::from(effect) } else { 0 },
        u32::from(brightness > 0x10) + u32::from(brightness > 0x80),
        u32::from(speed >= 3) + u32::from(speed >= 5),
    ])
}

fn lod_kind(model: Model) -> OptKind {
    if model.ultra {
        return choices(
            &[
                "0.7 mm", "0.8 mm", "0.9 mm", "1.0 mm", "1.1 mm", "1.2 mm", "1.3 mm", "1.4 mm",
                "1.5 mm", "1.6 mm", "1.7 mm",
            ],
            1,
        );
    }
    choices(&["1 mm", "2 mm"], 1)
}

fn option_value(kind: &OptKind, value: u32) -> bool {
    match kind {
        OptKind::Toggle => value <= 1,
        OptKind::Choice(items) => items.iter().any(|item| item.0 == value),
        OptKind::Range { min, max, step, .. } => {
            value >= *min && value <= *max && (value - min) % step == 0
        }
    }
}

fn option_specs(io: &MouseIo, model: Model, id: u16) -> Vec<OptSpec> {
    let mut options = Vec::new();
    let kind = lod_kind(model);
    if let Ok(value) = io.data::<2>(LOD).and_then(|raw| pair_value(&raw)) {
        if option_value(&kind, u32::from(value)) {
            options.push(spec("lod", "Lift-off distance", kind));
        }
    }
    if let Ok(raw) = io.data::<10>(ADVANCED) {
        let debounce = OptKind::Choice(
            [0, 1, 2, 4, 8, 15, 20]
                .into_iter()
                .map(|ms| (ms, format!("{ms} ms")))
                .collect(),
        );
        let sleep_time = OptKind::Choice(
            [30, 60, 120, 180, 300, 600, 1200, 1800]
                .into_iter()
                .map(|seconds| (seconds, format!("{seconds} s")))
                .collect(),
        );
        for (i, option) in [
            spec("debounce", "Debounce", debounce),
            spec("motion_sync", "Motion Sync", OptKind::Toggle),
            spec("sleep", "Sleep time", sleep_time),
            spec("angle_snap", "Angle snapping", OptKind::Toggle),
            spec("ripple", "Ripple control", OptKind::Toggle),
        ]
        .into_iter()
        .enumerate()
        {
            if advanced(&raw, i).is_ok() {
                options.push(option);
            }
        }
    }
    if io.data::<6>(SENSOR).and_then(|raw| sensor(&raw)).is_ok() {
        let levels = ["Basic", "Competitive", "Competitive MAX"];
        // MAX write/read-back is documented for this particular R1 Pro.
        options.push(spec(
            "sensor_mode",
            "Sensor performance",
            choices(&levels[..if id == 0x0208 { 3 } else { 2 }], 0),
        ));
    }
    if io.data::<8>(LIGHT).and_then(|raw| light(&raw)).is_ok() {
        options.extend([
            spec(
                "led_effect",
                "DPI LED effect",
                choices(&["Off", "Steady", "Breathing"], 0),
            ),
            spec(
                "led_brightness",
                "DPI LED brightness",
                choices(&["Low", "Medium", "High"], 0),
            ),
            spec(
                "led_speed",
                "DPI LED speed",
                choices(&["Slow", "Medium", "Fast"], 0),
            ),
        ]);
    }
    options
}

pub fn scan(colls: &[Coll]) -> Vec<Mouse> {
    let Ok(_guard) = IO.lock() else {
        return Vec::new();
    };
    let mut found: BTreeMap<String, Mouse> = BTreeMap::new();
    for c in colls {
        let Some((link, ceiling)) = collection(c) else {
            continue;
        };
        let Some(dev) = Dev::open(c) else { continue };
        let io = MouseIo(dev);
        let Ok(id) = io.identity() else { continue };
        let Some(model) = model(id) else { continue };
        let Ok(system) = io.system() else { continue };
        if io.profile().is_err() {
            continue;
        }
        let key = format!("atk:{}", model.slug);
        let ceiling = if link == Link::Cable {
            ceiling.max(system.rate)
        } else {
            ceiling
        };
        let rates: Vec<_> = RATE_CODES
            .iter()
            .map(|entry| entry.0)
            .filter(|rate| *rate <= ceiling.min(model.max_rate))
            .collect();
        // Prefer the widest responding link. On a tie, use the direct cable.
        if found.get(&key).is_some_and(|old| {
            old.caps.rates.len() > rates.len()
                || (old.caps.rates.len() == rates.len() && old.link == Link::Cable)
        }) {
            continue;
        }
        let caps = Caps {
            dpi_min: if model.ultra { 10 } else { 50 },
            dpi_max: model.max_dpi,
            dpi_step: if model.ultra { 10 } else { 50 },
            max_stages: STAGES,
            rates,
            profiles: PROFILES,
            stage_colors: read_colors(&io, system.count).is_ok(),
            options: option_specs(&io, model, id),
        };
        found.insert(
            key.clone(),
            Mouse {
                key,
                name: model.name.into(),
                family: Family::Atk,
                link,
                caps,
                dev: DevRef::Atk {
                    path: c.path.clone(),
                    pid: c.pid,
                    model: id,
                },
            },
        );
    }
    found.into_values().collect()
}

fn open(m: &Mouse) -> Result<(MouseIo, u16, Model), String> {
    let DevRef::Atk {
        path,
        pid,
        model: id,
    } = &m.dev
    else {
        return Err("Not an ATK mouse".into());
    };
    let model = model(*id).ok_or("Unknown ATK mouse model")?;
    let coll = hid::enumerate()
        .into_iter()
        .find(|c| {
            c.path == *path && c.pid == *pid && collection(c).is_some_and(|link| link.0 == m.link)
        })
        .ok_or("ATK mouse disconnected")?;
    let io = MouseIo(Dev::open(&coll).ok_or("Could not open ATK mouse")?);
    expect_identity(&io, *id)?;
    Ok((io, *id, model))
}

fn expect_identity(io: &MouseIo, id: u16) -> Result<(), String> {
    if io.identity()? != id {
        return Err("ATK mouse identity changed".into());
    }
    Ok(())
}

fn option_row<const N: usize>(
    io: &MouseIo,
    m: &Mouse,
    ids: &[&str],
    address: u16,
) -> Result<Option<[u8; N]>, String> {
    if m.caps
        .options
        .iter()
        .any(|option| ids.contains(&option.id.as_str()))
    {
        io.data(address).map(Some)
    } else {
        Ok(None)
    }
}

pub fn read(m: &Mouse) -> Result<Settings, String> {
    let _guard = IO.lock().map_err(|_| "ATK I/O lock failed")?;
    let (io, _, model) = open(m)?;
    let slot = io.profile()?;
    let system = io.system()?;
    let dpi = (0..system.count)
        .map(|i| {
            let raw = io.data::<4>(DPI + u16::from(i) * 4)?;
            decode_dpi(&raw, model.ultra).map(|axes| axes.0)
        })
        .collect::<Result<Vec<_>, String>>()?;
    let colors = if m.caps.stage_colors {
        read_colors(&io, system.count)?
    } else {
        Vec::new()
    };
    let adv = option_row::<10>(&io, m, &ADVANCED_IDS, ADVANCED)?;
    let led = option_row::<8>(&io, m, &LIGHT_IDS, LIGHT)?
        .map(|raw| light(&raw))
        .transpose()?;
    let mut options = BTreeMap::new();
    for option in &m.caps.options {
        let id = option.id.as_str();
        let value = match id {
            "lod" => u32::from(pair_value(&io.data::<2>(LOD)?)?),
            "sensor_mode" => sensor(&io.data::<6>(SENSOR)?)?,
            _ => {
                if let (Some(raw), Some(index)) =
                    (&adv, ADVANCED_IDS.iter().position(|key| *key == id))
                {
                    advanced(raw, index)?
                } else if let (Some(values), Some(index)) =
                    (led, LIGHT_IDS.iter().position(|key| *key == id))
                {
                    values[index]
                } else {
                    continue;
                }
            }
        };
        options.insert(option.id.clone(), value);
    }
    let std_buttons = std_side_buttons(&io).unwrap_or(false);
    io.expect_profile(slot)?;
    Ok(Settings {
        dpi,
        stage: system.stage,
        rate: system.rate,
        colors,
        options,
        std_buttons,
        ..Default::default()
    })
}

type Changes = Vec<(u16, Vec<u8>)>;

/// Button records (atk-control controller.py, same as ATK HUB): 4 bytes each, class, value1,
/// value2, 0x55 - sum. Left 0x60, Right 0x64, Middle 0x68, Back 0x6c, Forward 0x70, bottom 0x74.
/// Class 1 = mouse button (value1 01 left, 02 right, 04 middle, 08 back, 10 forward); ATK HUB also
/// stores macros (6) and shortcuts (5) here, per onboard profile.
const BACK_BUTTON: u16 = 0x006c;
const FORWARD_BUTTON: u16 = 0x0070;

fn button_record(class: u8, v1: u8, v2: u8) -> [u8; 4] { [class, v1, v2, CHECK.wrapping_sub(class.wrapping_add(v1).wrapping_add(v2))] }

/// Plain Back / Forward (class 1, or class 0 = the slot's own default).
fn std_side_buttons(io: &MouseIo) -> Result<bool, String> {
    let back = io.data::<4>(BACK_BUTTON)?;
    let fwd = io.data::<4>(FORWARD_BUTTON)?;
    let ok = |r: [u8; 4], want: [u8; 4]| r == want || r == button_record(0, 0, 0);
    Ok(ok(back, button_record(1, 0x08, 0)) && ok(fwd, button_record(1, 0x10, 0)))
}

/// Back and Forward become plain buttons again (Glance plays their bindings itself).
fn plan_side_buttons(io: &MouseIo, changes: &mut Changes) -> Result<(), String> {
    for (addr, v) in [(BACK_BUTTON, 0x08u8), (FORWARD_BUTTON, 0x10)] {
        let want = button_record(1, v, 0);
        let now = io.data::<4>(addr)?;
        if now != want && now != button_record(0, 0, 0) { changes.push((addr, want.to_vec())); }
    }
    Ok(())
}

fn plan_dpi(
    io: &MouseIo,
    m: &Mouse,
    model: Model,
    index: u8,
    count: u8,
    dpi: u32,
    changes: &mut Changes,
) -> Result<(), String> {
    let address = DPI + u16::from(index) * 4;
    let raw = io.data::<4>(address)?;
    // The public settings carry one DPI per stage. Preserve asymmetric axes on a no-op.
    match decode_dpi(&raw, model.ultra) {
        Ok((x, _)) if x == dpi => return Ok(()),
        Err(error) if index < count => return Err(error),
        _ => {} // A newly enabled stage may have an uninitialized record.
    }
    changes.push((address, encode_dpi(dpi, &m.caps, model.ultra)?.to_vec()));
    Ok(())
}

fn plan_rate(m: &Mouse, old: u16, new: u16, changes: &mut Changes) -> Result<(), String> {
    if old == new {
        return Ok(());
    }
    let code = rate_code(new)
        .filter(|_| m.caps.rates.contains(&new))
        .ok_or_else(|| format!("{new} Hz is unavailable on this ATK link"))?;
    changes.push((SYSTEM, pair(code).to_vec()));
    Ok(())
}

fn plan_options(
    io: &MouseIo,
    m: &Mouse,
    s: &Settings,
    changes: &mut Changes,
) -> Result<(), String> {
    let requested = |id: &str| {
        m.caps
            .options
            .iter()
            .find(|option| option.id == id)
            .and_then(|option| s.options.get(id).map(|value| (option, *value)))
    };
    let checked = |option: &OptSpec, value| {
        if option_value(&option.kind, value) {
            Ok(value as u8)
        } else {
            Err(format!("Unsupported ATK {} value {value}", option.id))
        }
    };

    if let Some((option, value)) = requested("lod") {
        let raw = io.data::<2>(LOD)?;
        if value != u32::from(pair_value(&raw)?) {
            changes.push((LOD, pair(checked(option, value)?).to_vec()));
        }
    }
    if ADVANCED_IDS.iter().any(|id| requested(id).is_some()) {
        let raw = io.data::<10>(ADVANCED)?;
        let mut updated = raw;
        for (i, id) in ADVANCED_IDS.iter().enumerate() {
            if let Some((option, value)) = requested(id) {
                if value != advanced(&raw, i)? {
                    let byte = if *id == "sleep" {
                        if !option_value(&option.kind, value) {
                            return Err("Invalid ATK sleep time".into());
                        }
                        (value / 10) as u8
                    } else {
                        checked(option, value)?
                    };
                    updated[i * 2..][..2].copy_from_slice(&pair(byte));
                }
            }
        }
        if updated != raw {
            changes.push((ADVANCED, updated.to_vec()));
        }
    }
    if let Some((option, value)) = requested("sensor_mode") {
        let mut raw = io.data::<6>(SENSOR)?;
        if value != sensor(&raw)? {
            raw[4..6].copy_from_slice(&pair(checked(option, value)?));
            changes.push((SENSOR, raw.to_vec()));
        }
    }
    if LIGHT_IDS.iter().any(|id| requested(id).is_some()) {
        let raw = io.data::<8>(LIGHT)?;
        let previous = light(&raw)?;
        let mut next = previous;
        for (i, id) in LIGHT_IDS.iter().enumerate() {
            if let Some((option, value)) = requested(id) {
                next[i] = u32::from(checked(option, value)?);
            }
        }
        let [effect, brightness, speed] = next;
        let mut updated = raw;
        if effect != previous[0] {
            updated[..2].copy_from_slice(&pair(effect as u8));
            updated[6..8].copy_from_slice(&pair(u8::from(effect != 0)));
        }
        if brightness != previous[1] || (effect != 0 && previous[0] == 0) {
            updated[2..4].copy_from_slice(&pair(BRIGHTNESS[brightness as usize]));
        }
        if speed != previous[2] {
            updated[4..6].copy_from_slice(&pair(SPEED[speed as usize]));
        }
        if updated != raw {
            changes.push((LIGHT, updated.to_vec()));
        }
    }
    Ok(())
}

fn plan_colors(
    io: &MouseIo,
    s: &Settings,
    system: &System,
    changes: &mut Changes,
) -> Result<(), String> {
    if s.colors.len() > s.dpi.len() {
        return Err("More ATK colors than DPI stages".into());
    }
    let required = if s.dpi.len() > usize::from(system.count) {
        s.dpi.len()
    } else {
        s.colors.len()
    };
    let fallback = if required > s.colors.len() {
        let index = u16::from(system.stage);
        let raw = io.data::<8>(COLOR + (index / 2) * 8)?;
        let offset = usize::from(index % 2) * 4;
        decode_color(&raw[offset..][..4])?
    } else {
        0
    };
    for index in (0..required).step_by(2) {
        let address = COLOR + index as u16 * 4;
        let raw = io.data::<8>(address)?;
        let mut updated = raw;
        for (slot, record) in updated
            .chunks_exact_mut(4)
            .take(required - index)
            .enumerate()
        {
            if let Some(color) = s.colors.get(index + slot) {
                record.copy_from_slice(&encode_color(*color)?);
            } else if index + slot >= usize::from(system.count) && decode_color(record).is_err() {
                record.copy_from_slice(&encode_color(fallback)?);
            }
        }
        if updated != raw {
            changes.push((address, updated.to_vec()));
        }
    }
    Ok(())
}

fn commit(io: &MouseIo, id: u16, original: u8) -> Result<(), String> {
    expect_identity(io, id)?;
    io.expect_profile(original)?;
    let temporary = (original + 1) % PROFILES;
    // CompX commits the working bank when leaving it.
    let switched = io.switch(temporary, 180);
    expect_identity(io, id)?;
    if let Err(error) = switched {
        // A late reply can leave the mouse on the temporary bank.
        if io.expect_profile(temporary).is_err() {
            return Err(error);
        }
    }
    if let Err(error) = io.switch(original, 220) {
        expect_identity(io, id)?;
        match io.profile()? {
            slot if slot == original => return Ok(()),
            slot if slot == temporary => return io.switch(original, 220),
            _ => return Err(error),
        }
    }
    Ok(())
}

fn verify(io: &MouseIo, address: u16, expected: &[u8]) -> Result<(), String> {
    let actual = if address < LOD {
        let offset = usize::from(address - SYSTEM);
        let system = io.data::<10>(SYSTEM)?;
        system.get(offset..offset + expected.len()) == Some(expected)
    } else {
        let raw = io.query(EEPROM_READ, address, expected.len() as u8)?;
        raw.get(..expected.len()) == Some(expected)
    };
    if !actual {
        return Err(format!("ATK did not retain register {address:#06x}"));
    }
    Ok(())
}

fn save(
    io: &MouseIo,
    id: u16,
    slot: u8,
    changes: Changes,
    pending: &mut PendingBanks,
) -> Result<(), String> {
    let bank = (io.0.coll.path.clone(), id, slot);
    if changes.is_empty() && !pending.contains(&bank) {
        return Ok(());
    }
    expect_identity(io, id)?;
    io.expect_profile(slot)?;
    for (address, data) in &changes {
        io.expect_profile(slot)?;
        pending.insert(bank.clone());
        io.send(&frame(EEPROM_WRITE, *address, data.len() as u8, data))?;
        // The write echo is optional. Read back the actual working register.
        sleep(Duration::from_millis(if *address == SYSTEM {
            150
        } else {
            75
        }));
        verify(io, *address, data)?;
    }
    commit(io, id, slot).map_err(|e| format!("ATK onboard save unconfirmed. {e}"))?;
    for (address, data) in &changes {
        verify(io, *address, data)?;
    }
    io.expect_profile(slot)?;
    pending.remove(&bank);
    Ok(())
}

pub fn write(m: &Mouse, s: &Settings) -> Result<(), String> {
    if s.dpi.is_empty() || s.dpi.len() > usize::from(STAGES) || usize::from(s.stage) >= s.dpi.len()
    {
        return Err("Invalid ATK stage count or active stage".into());
    }
    let mut pending = IO.lock().map_err(|_| "ATK I/O lock failed")?;
    let (io, id, model) = open(m)?;
    let slot = io.profile()?;
    let system = io.system()?;
    let mut changes = Vec::new();
    for (index, dpi) in s.dpi.iter().enumerate() {
        plan_dpi(&io, m, model, index as u8, system.count, *dpi, &mut changes)?;
    }
    if m.caps.stage_colors {
        plan_colors(&io, s, &system, &mut changes)?;
    }
    plan_options(&io, m, s, &mut changes)?;
    if s.std_buttons { plan_side_buttons(&io, &mut changes)?; }
    let count = s.dpi.len() as u8;
    if count != system.count && s.stage != system.stage {
        // The new count and stage must become valid together when shrinking.
        let data = [pair(count), pair(s.stage)].concat();
        changes.push((SYSTEM + 2, data));
    } else if count != system.count {
        changes.push((SYSTEM + 2, pair(count).to_vec()));
    } else if s.stage != system.stage {
        changes.push((SYSTEM + 4, pair(s.stage).to_vec()));
    }
    plan_rate(m, system.rate, s.rate, &mut changes)?;
    save(&io, id, slot, changes, &mut pending)
}

pub fn apply_live(m: &Mouse, s: &Settings) -> Result<(), String> {
    let dpi = *s
        .dpi
        .get(usize::from(s.stage))
        .ok_or("Invalid ATK DPI stage")?;
    let mut pending = IO.lock().map_err(|_| "ATK I/O lock failed")?;
    let (io, id, model) = open(m)?;
    let slot = io.profile()?;
    let system = io.system()?;
    let mut changes = Vec::new();
    plan_dpi(&io, m, model, system.stage, system.count, dpi, &mut changes)?;
    plan_rate(m, system.rate, s.rate, &mut changes)?;
    save(&io, id, slot, changes, &mut pending)
}

pub fn select_profile(m: &Mouse, slot: u8) -> Result<(), String> {
    if slot >= PROFILES {
        return Err("No such ATK profile".into());
    }
    let mut pending = IO.lock().map_err(|_| "ATK I/O lock failed")?;
    let (io, id, _) = open(m)?;
    let original = io.profile()?;
    if original == slot {
        return Ok(());
    }
    io.switch(slot, 180)?;
    pending.remove(&(io.0.coll.path.clone(), id, original));
    Ok(())
}

pub fn status(m: &Mouse) -> Status {
    let Ok(_guard) = IO.lock() else {
        return Status::default();
    };
    let Ok((io, _, _)) = open(m) else {
        return Status::default();
    };
    let mut status = Status {
        profile: io.profile().ok(),
        ..Status::default()
    };
    if let Ok(data) = io.query(BATTERY, 0, 0) {
        status.battery = data.first().copied().filter(|value| *value <= 100);
        status.charging = match data.get(1) {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        };
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compx_wire_checksum_and_reply_validation() {
        // ATK Control PROTOCOL.md, V1 getter frame for 0x17.
        let request = frame(0x17, 0, 0, &[]);
        assert_eq!(
            request,
            [0x08, 0x17, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x36]
        );
        let response = [
            0x08, 0x17, 0, 0, 0, 0x0a, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x2c,
        ];
        assert_eq!(reply(&response, &request).unwrap(), Some(&[0; 10][..]));
        assert!(reply(&response[..16], &request).is_err());
        let mut bad = response;
        bad[6] = 1;
        assert!(reply(&bad, &request).is_err());

        let read = frame(EEPROM_READ, 0x00a9, 10, &[]);
        assert_eq!(
            read,
            [0x08, 0x08, 0, 0, 0xa9, 0x0a, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x92]
        );
        let unrelated = frame(EEPROM_READ, 0x004c, 2, &[1, 0x54]);
        assert_eq!(reply(&unrelated, &read).unwrap(), None);
        let bad_length = frame(EEPROM_READ, 0x00a9, 11, &[]);
        assert!(reply(&bad_length, &read).is_err());
    }

    #[test]
    fn compx_dpi_records() {
        let caps = Caps {
            dpi_min: 50,
            dpi_max: 26000,
            ..Caps::default()
        };
        // 1200 DPI from the R1 Pro persistence trial, encoded with the step-50 table.
        assert_eq!(
            encode_dpi(1200, &caps, false).unwrap(),
            [0x17, 0x17, 0, 0x27]
        );
        assert_eq!(
            decode_dpi(&[0x17, 0x17, 0, 0x27], false).unwrap(),
            (1200, 1200)
        );
        assert_eq!(
            encode_dpi(26000, &caps, false).unwrap(),
            [0x07, 0x07, 0x88, 0xbf]
        );
        assert!(encode_dpi(1225, &caps, false).is_err());
        assert!(decode_dpi(&[0x17, 0x17, 0, 0], false).is_err());

        // Ultra capture in PROTOCOL.md (check byte calculated from the logged three bytes).
        let ultra = [0x3f, 0x3f, 0x44, 0x93];
        assert_eq!(decode_dpi(&ultra, true).unwrap(), (3200, 3200));
        assert_eq!(encode_dpi(3200, &caps, true).unwrap(), ultra);
        let high = encode_dpi(26000, &caps, true).unwrap();
        assert_eq!(decode_dpi(&high, true).unwrap(), (26000, 26000));
    }

    #[test]
    fn compx_polling_codes_and_pair_checksums() {
        for (rate, code) in [
            (125, 8),
            (250, 4),
            (500, 2),
            (1000, 1),
            (2000, 0x10),
            (4000, 0x20),
            (8000, 0x40),
        ] {
            assert_eq!(rate_code(rate), Some(code));
            assert_eq!(rate_from_code(code), Some(rate));
        }
        assert_eq!(pair(0x20), [0x20, 0x35]);
        assert!(pair_value(&[0x20, 0x34]).is_err());
        assert_eq!(rate_from_code(0x03), None);
    }

    #[test]
    fn allowlist_requires_the_v1_mouse_collection() {
        let mut c = Coll {
            path: vec![],
            vid: 0x3554,
            pid: 0xf58a,
            page: 0xff02,
            usage: 2,
            in_len: 17,
            out_len: 17,
            feat_len: 0,
        };
        assert_eq!(collection(&c), Some((Link::Receiver, 1000)));
        c.pid = 0xf58c;
        assert_eq!(collection(&c), Some((Link::Cable, 1000)));
        c.pid = 0xfa09; // VGN keyboard
        assert_eq!(collection(&c), None);
        c.pid = 0xf58a;
        c.page = 0xff05;
        assert_eq!(collection(&c), None);
        c.page = 0xff02;
        for (vid, pid) in [(0x046d, 0xc53f), (0x3151, 0x4002)] {
            c.vid = vid;
            c.pid = pid;
            assert_eq!(collection(&c), None);
        }
    }
}
