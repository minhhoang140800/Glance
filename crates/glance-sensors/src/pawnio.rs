use std::arch::x86_64::__cpuid;
use std::mem::transmute;

use windows::core::{s, w, HRESULT, PCSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, RelationProcessorPackage, GROUP_AFFINITY,
    PROCESSOR_RELATIONSHIP, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentThread, ReleaseMutex, SetThreadGroupAffinity, WaitForSingleObject,
};
use windows::Win32::UI::Shell::IsUserAnAdmin;

use crate::dll::{machine_path, program_files, Dll};
use crate::TempSource;

type Open = unsafe extern "system" fn(*mut HANDLE) -> HRESULT;
type Load = unsafe extern "system" fn(HANDLE, *const u8, usize) -> HRESULT;
type Execute = unsafe extern "system" fn(
    HANDLE,
    PCSTR,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> HRESULT;
type Close = unsafe extern "system" fn(HANDLE) -> HRESULT;

const INTEL_TEMPERATURE_TARGET: u64 = 0x1a2;
const INTEL_PACKAGE_THERM_STATUS: u64 = 0x1b1;
const AMD_TCTL: u64 = 0x0005_9800;

enum CpuKind {
    Intel,
    Amd,
}

impl CpuKind {
    fn detect() -> Option<Self> {
        let id = __cpuid(0);
        let vendor = (id.ebx, id.edx, id.ecx);
        if id.eax < 1 {
            return None;
        }
        let signature = __cpuid(1).eax;
        let family = (signature >> 8) & 0xf;
        let family = if family == 0xf {
            family + ((signature >> 20) & 0xff)
        } else {
            family
        };
        match vendor {
            // CPUID.06H:EAX[6] advertises package thermal management.
            (0x756e6547, 0x49656e69, 0x6c65746e)
                if id.eax >= 6 && __cpuid(6).eax & (1 << 6) != 0 =>
            {
                Some(Self::Intel)
            }
            (0x68747541, 0x69746e65, 0x444d4163) if matches!(family, 0x17 | 0x19 | 0x1a) => {
                Some(Self::Amd)
            }
            _ => None,
        }
    }
}

struct PawnSession {
    handle: HANDLE,
    execute: Execute,
    close: Close,
    _dll: Dll,
}

impl PawnSession {
    fn open(dll: Dll, blob: &[u8]) -> Result<Self, TempSource> {
        let get = |name| dll.symbol(name).ok_or(TempSource::NeedsDriver);
        // PawnIOLib exports the HRESULT variants with these signatures on Windows x64.
        let (open, load, execute, close): (Open, Load, Execute, Close) = unsafe {
            (
                transmute(get(s!("pawnio_open"))?),
                transmute(get(s!("pawnio_load"))?),
                transmute(get(s!("pawnio_execute"))?),
                transmute(get(s!("pawnio_close"))?),
            )
        };
        let mut handle = HANDLE::default();
        let status = unsafe { open(&mut handle) };
        if status.is_err() || handle.is_invalid() {
            return Err(if status.0 as u32 == 0x8007_0005 {
                TempSource::NeedsAdmin
            } else {
                TempSource::NeedsDriver
            });
        }

        let session = Self {
            handle,
            execute,
            close,
            _dll: dll,
        };
        let status = unsafe { load(handle, blob.as_ptr(), blob.len()) };
        if status.is_err() {
            return Err(driver_error(status));
        }
        Ok(session)
    }

    fn read(&self, name: PCSTR, register: u64) -> Result<u64, TempSource> {
        let mut output = 0;
        let mut returned = 0;
        let status = unsafe {
            (self.execute)(
                self.handle,
                name,
                &register,
                1,
                &mut output,
                1,
                &mut returned,
            )
        };
        if status.is_err() {
            return Err(driver_error(status));
        }
        if returned != 1 {
            return Err(TempSource::Unsupported);
        }
        Ok(output)
    }
}

impl Drop for PawnSession {
    fn drop(&mut self) {
        let _ = unsafe { (self.close)(self.handle) };
    }
}

fn driver_error(status: HRESULT) -> TempSource {
    match status.0 as u32 {
        // Invalid handle, device not connected, or device no longer present.
        0x8007_0006 | 0x8007_048f | 0x8007_01b1 => TempSource::NeedsDriver,
        _ => TempSource::Unsupported,
    }
}

struct PciMutex(HANDLE);

impl PciMutex {
    fn open() -> Result<Self, TempSource> {
        // Name specified by AMDFamily17, shared with other hardware monitors.
        unsafe { CreateMutexW(None, false, w!(r"Global\Access_PCI")) }
            .map(Self)
            .map_err(|_| TempSource::Unsupported)
    }

    fn lock(&self) -> Result<PciLock<'_>, TempSource> {
        match unsafe { WaitForSingleObject(self.0, 50) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(PciLock { mutex: self }),
            _ => Err(TempSource::Unsupported),
        }
    }
}

impl Drop for PciMutex {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct PciLock<'a> {
    mutex: &'a PciMutex,
}

impl Drop for PciLock<'_> {
    fn drop(&mut self) {
        let _ = unsafe { ReleaseMutex(self.mutex.0) };
    }
}

fn intel_packages() -> Option<Vec<GROUP_AFFINITY>> {
    type ProcessorInfo = SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX;
    const SIZE_OFFSET: usize = std::mem::offset_of!(ProcessorInfo, Size);
    const MASK_OFFSET: usize = std::mem::offset_of!(ProcessorInfo, Anonymous)
        + std::mem::offset_of!(PROCESSOR_RELATIONSHIP, GroupMask);
    const MIN_RECORD: usize = MASK_OFFSET + size_of::<GROUP_AFFINITY>();

    let mut bytes = 0;
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationProcessorPackage, None, &mut bytes) };
    // Use the Win32 record's alignment even though its size varies by group count.
    let mut buffer =
        vec![ProcessorInfo::default(); (bytes as usize).div_ceil(size_of::<ProcessorInfo>())];
    unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorPackage,
            Some(buffer.as_mut_ptr()),
            &mut bytes,
        )
    }
    .ok()?;
    let start = buffer.as_ptr().cast::<u8>();
    let mut packages = Vec::new();
    let mut offset = 0;
    while offset < bytes as usize {
        let remaining = bytes as usize - offset;
        if remaining < MIN_RECORD {
            return None;
        }
        // The query requests package records only. Every record has a header and
        // at least one full GROUP_AFFINITY in the variable-length GroupMask array.
        let (length, affinity) = unsafe {
            let record = start.add(offset);
            (
                record.add(SIZE_OFFSET).cast::<u32>().read_unaligned() as usize,
                record
                    .add(MASK_OFFSET)
                    .cast::<GROUP_AFFINITY>()
                    .read_unaligned(),
            )
        };
        if !(MIN_RECORD..=remaining).contains(&length) || affinity.Mask == 0 {
            return None;
        }
        packages.push(affinity);
        offset += length;
    }
    Some(packages)
}

struct RestoreAffinity(GROUP_AFFINITY);

impl Drop for RestoreAffinity {
    fn drop(&mut self) {
        let _ = unsafe { SetThreadGroupAffinity(GetCurrentThread(), &self.0, None) };
    }
}

struct IntelPackage {
    affinity: Option<GROUP_AFFINITY>,
    tj_max: f32,
}

impl IntelPackage {
    fn with_affinity<T>(
        affinity: Option<&GROUP_AFFINITY>,
        read: impl FnOnce() -> Result<T, TempSource>,
    ) -> Result<T, TempSource> {
        let mut previous = GROUP_AFFINITY::default();
        let _restore = if let Some(affinity) = affinity {
            if !unsafe { SetThreadGroupAffinity(GetCurrentThread(), affinity, Some(&mut previous)) }
                .as_bool()
            {
                return Err(TempSource::Unsupported);
            }
            Some(RestoreAffinity(previous))
        } else {
            None
        };
        read()
    }

    fn open(session: &PawnSession, affinity: Option<GROUP_AFFINITY>) -> Result<Self, TempSource> {
        let target = Self::with_affinity(affinity.as_ref(), || {
            session.read(s!("ioctl_read_msr"), INTEL_TEMPERATURE_TARGET)
        })?;
        let tj_max = intel_tj_max(target).ok_or(TempSource::Unsupported)?;
        Ok(Self { affinity, tj_max })
    }

    fn read(&self, session: &PawnSession) -> Result<f32, TempSource> {
        let status = Self::with_affinity(self.affinity.as_ref(), || {
            session.read(s!("ioctl_read_msr"), INTEL_PACKAGE_THERM_STATUS)
        })?;
        Ok(intel_package_celsius(self.tj_max, status))
    }
}

enum Decoder {
    Intel(Vec<IntelPackage>),
    Amd { pci: PciMutex },
}

pub(crate) struct CpuTemp {
    session: PawnSession,
    decoder: Decoder,
}

impl CpuTemp {
    pub(crate) fn open() -> Result<Self, TempSource> {
        let kind = CpuKind::detect().ok_or(TempSource::Unsupported)?;
        let install = machine_path(
            w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO"),
            w!("InstallLocation"),
        )
        .or_else(|| program_files().map(|path| path.join("PawnIO")))
        .ok_or(TempSource::NeedsDriver)?;
        // When both prerequisites are absent, report the missing installation first.
        let dll_path = install.join("PawnIOLib.dll");
        if !dll_path.is_file() {
            return Err(TempSource::NeedsDriver);
        }
        if !unsafe { IsUserAnAdmin() }.as_bool() {
            return Err(TempSource::NeedsAdmin);
        }
        let dll = Dll::absolute(&dll_path).ok_or(TempSource::NeedsDriver)?;
        let module = match kind {
            CpuKind::Intel => "IntelMSR.bin",
            CpuKind::Amd => "AMDFamily17.bin",
        };
        let exe = std::env::current_exe().map_err(|_| TempSource::NeedsDriver)?;
        let directory = exe.parent().ok_or(TempSource::NeedsDriver)?;
        let blob = std::fs::read(directory.join("pawnio").join(module))
            .map_err(|_| TempSource::NeedsDriver)?;
        let session = PawnSession::open(dll, &blob)?;
        let decoder = match kind {
            CpuKind::Intel => {
                let packages = intel_packages().unwrap_or_default();
                let packages = if packages.len() < 2 {
                    vec![IntelPackage::open(&session, None)?]
                } else {
                    packages
                        .into_iter()
                        .map(|affinity| IntelPackage::open(&session, Some(affinity)))
                        .collect::<Result<_, _>>()?
                };
                Decoder::Intel(packages)
            }
            CpuKind::Amd => Decoder::Amd {
                pci: PciMutex::open()?,
            },
        };
        Ok(Self { session, decoder })
    }

    pub(crate) fn read(&self) -> Result<f32, TempSource> {
        match &self.decoder {
            Decoder::Intel(packages) => {
                let mut hottest: Option<f32> = None;
                let mut error = TempSource::Unsupported;
                for package in packages {
                    match package.read(&self.session) {
                        Ok(value) => hottest = Some(hottest.map_or(value, |peak| peak.max(value))),
                        Err(source) => error = source,
                    }
                }
                hottest.ok_or(error)
            }
            Decoder::Amd { pci } => {
                let _lock = pci.lock()?;
                let value = self.session.read(s!("ioctl_read_smn"), AMD_TCTL)?;
                amd_tctl(value as u32).ok_or(TempSource::Unsupported)
            }
        }
    }
}

fn intel_tj_max(target: u64) -> Option<f32> {
    let degrees = ((target >> 16) & 0xff) as u8;
    (degrees != 0 && degrees != u8::MAX).then_some(f32::from(degrees))
}

fn intel_package_celsius(tj_max: f32, status: u64) -> f32 {
    let delta = ((status >> 16) & 0x7f) as u8;
    // Unlike IA32_THERM_STATUS, the package MSR has no Reading Valid bit.
    tj_max - f32::from(delta)
}

fn amd_tctl(value: u32) -> Option<f32> {
    let degrees = (value >> 21) as f32 * 0.125;
    let range_offset = if value & (1 << 19) != 0 { 49.0 } else { 0.0 };
    (value != u32::MAX).then_some(degrees - range_offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intel_tj_max_and_package_delta() {
        assert_eq!(intel_tj_max((100 << 16) | (8 << 24)), Some(100.0));
        assert_eq!(intel_tj_max(0), None);
        assert_eq!(intel_tj_max(0xff << 16), None);
        assert_eq!(intel_package_celsius(100.0, 37 << 16), 63.0);
        assert_eq!(intel_package_celsius(100.0, 0), 100.0);
    }

    #[test]
    fn amd_scale_and_range_offset() {
        assert_eq!(amd_tctl(481 << 21), Some(60.125));
        assert_eq!(amd_tctl((481 << 21) | (1 << 19)), Some(11.125));
        assert_eq!(amd_tctl(u32::MAX), None);
    }
}
