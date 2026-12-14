use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue,
    PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT, PDH_FMT_COUNTERVALUE,
    PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
};
use windows::Win32::System::SystemInformation::{
    GetPhysicallyInstalledSystemMemory, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetSystemTimes;

use crate::Memory;

// pdh.h defines this flag, but windows 0.101 does not expose it.
const PDH_FMT_NOCAP100: PDH_FMT = PDH_FMT(0x8000);

pub(crate) struct Load {
    pdh: Option<ProcessorUtility>,
    previous: Option<SystemTimes>,
}

impl Load {
    pub(crate) fn new() -> Self {
        Self {
            pdh: ProcessorUtility::open(),
            previous: None,
        }
    }

    pub(crate) fn read(&mut self) -> Option<f32> {
        // Use GetSystemTimes as primary source to match Task Manager (avoids Turbo Boost >100% scaling).
        let current = SystemTimes::read();
        let previous = std::mem::replace(&mut self.previous, current);
        current
            .and_then(|cur| previous.and_then(|prev| cur.load_since(prev)))
            .or_else(|| self.pdh.as_mut().and_then(ProcessorUtility::read))
    }
}

struct ProcessorUtility {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    primed: bool,
}

impl ProcessorUtility {
    fn open() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } != 0 {
            return None;
        }
        let mut utility = Self {
            query,
            counter: PDH_HCOUNTER::default(),
            primed: false,
        };
        let status = unsafe {
            PdhAddEnglishCounterW(
                query,
                w!(r"\Processor Information(_Total)\% Processor Utility"),
                0,
                &mut utility.counter,
            )
        };
        (status == 0).then_some(utility)
    }

    fn read(&mut self) -> Option<f32> {
        let collected = unsafe { PdhCollectQueryData(self.query) } == 0;
        let had_sample = std::mem::replace(&mut self.primed, collected);
        if !collected || !had_sample {
            return None;
        }
        let mut value = PDH_FMT_COUNTERVALUE::default();
        let status = unsafe {
            PdhGetFormattedCounterValue(
                self.counter,
                PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOCAP100.0),
                None,
                &mut value,
            )
        };
        if status != 0 || !matches!(value.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA) {
            return None;
        }
        clamp_percent(unsafe { value.Anonymous.doubleValue })
    }
}

impl Drop for ProcessorUtility {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}

#[derive(Clone, Copy)]
struct SystemTimes {
    idle: u64,
    kernel: u64,
    user: u64,
}

impl SystemTimes {
    fn read() -> Option<Self> {
        let (mut idle, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
        let ticks = |value: FILETIME| {
            u64::from(value.dwHighDateTime) << 32 | u64::from(value.dwLowDateTime)
        };
        Some(Self {
            idle: ticks(idle),
            kernel: ticks(kernel),
            user: ticks(user),
        })
    }

    fn load_since(self, previous: Self) -> Option<f32> {
        let kernel = self.kernel.checked_sub(previous.kernel)?;
        let user = self.user.checked_sub(previous.user)?;
        let idle = self.idle.checked_sub(previous.idle)?;
        let total = kernel.checked_add(user)?;
        let busy = total.checked_sub(idle)?; // Kernel time includes idle time.
        clamp_percent(100.0 * busy as f64 / total as f64)
    }
}

fn clamp_percent(value: f64) -> Option<f32> {
    value.is_finite().then(|| value.clamp(0.0, 100.0) as f32)
}

pub(crate) fn installed_memory() -> Option<u64> {
    let mut kib = 0;
    unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) }.ok()?;
    kib.checked_mul(1024)
}

pub(crate) fn memory(installed_bytes: u64) -> Option<Memory> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(Memory {
        used_bytes: status.ullTotalPhys.checked_sub(status.ullAvailPhys)?,
        total_bytes: status.ullTotalPhys,
        installed_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_processor_utility() {
        assert_eq!(clamp_percent(-10.0), Some(0.0));
        assert_eq!(clamp_percent(23.5), Some(23.5));
        assert_eq!(clamp_percent(132.0), Some(100.0));
        assert_eq!(clamp_percent(f64::NAN), None);
    }

    #[test]
    fn system_times_subtracts_idle_from_kernel() {
        let first = SystemTimes {
            idle: 100,
            kernel: 200,
            user: 300,
        };
        let second = SystemTimes {
            idle: 130,
            kernel: 240,
            user: 310,
        };
        assert_eq!(second.load_since(first), Some(40.0));
        assert_eq!(first.load_since(first), None);
        assert_eq!(first.load_since(second), None);
    }

    #[test]
    #[ignore = "reads live Windows counters"]
    fn live_cpu_backends() {
        let mut pdh = ProcessorUtility::open();
        let first = SystemTimes::read();
        pdh.as_mut().and_then(ProcessorUtility::read);
        std::thread::sleep(std::time::Duration::from_secs(1));
        eprintln!("PDH: {:?}", pdh.as_mut().and_then(ProcessorUtility::read));
        eprintln!(
            "GetSystemTimes: {:?}",
            SystemTimes::read()
                .zip(first)
                .and_then(|(current, previous)| current.load_since(previous))
        );
    }
}
