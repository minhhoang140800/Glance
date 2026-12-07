use std::cell::OnceCell;
use std::ffi::{c_void, CString, OsString};
use std::mem::transmute;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows::core::{s, w, PCSTR, PCWSTR};
use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::DXCore::{
    DXCoreCreateAdapterFactory, IDXCoreAdapter, IDXCoreAdapterFactory, IsIntegrated,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE,
};

use crate::dll::{program_files, Dll};

const NVIDIA: u32 = 0x10de;
const AMD: u32 = 0x1002;

#[derive(Default)]
pub(crate) struct GpuTemp {
    main: Option<DXGI_ADAPTER_DESC1>,
    adapter: Option<KmtAdapter>,
    nvidia_count: usize,
    vendor: OnceCell<Option<VendorTemp>>,
}

impl GpuTemp {
    pub(crate) fn open() -> Self {
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
            return Self::default();
        };
        let core = unsafe { DXCoreCreateAdapterFactory::<IDXCoreAdapterFactory>() }.ok();
        let mut best = None;
        let mut nvidia_count = 0;
        for adapter in (0..).map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok()) {
            let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
                continue;
            };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            nvidia_count += usize::from(desc.VendorId == NVIDIA);
            let discrete = core
                .as_ref()
                .and_then(|core| is_discrete(core, desc.AdapterLuid))
                .unwrap_or(desc.DedicatedVideoMemory > 0);
            let rank = (discrete, desc.DedicatedVideoMemory);
            if best.as_ref().is_none_or(|(highest, _)| rank > *highest) {
                best = Some((rank, desc));
            }
        }
        let main = best.map(|(_, desc)| desc);
        Self {
            adapter: main
                .as_ref()
                .and_then(|desc| KmtAdapter::open(desc.AdapterLuid)),
            main,
            nvidia_count,
            vendor: OnceCell::new(),
        }
    }

    pub(crate) fn describe(&self) -> String {
        let Some(desc) = self.main.as_ref() else { return "no GPU adapter".into() };
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..len]);
        let kmt = self.adapter.as_ref().map(|a| match a.temperature() { Some(t) => format!("{t:.1}"), None => "none".into() });
        let vendor = self.vendor.get().map(|v| v.as_ref().map(|v| v.temperature()));
        format!("{name} vendor {:04x}, kmt {:?}, vendor backend {:?}, nvidia {}", desc.VendorId, kmt, vendor, self.nvidia_count)
    }

    pub(crate) fn has_backend(&self) -> bool {
        self.adapter.is_some()
            || self
                .main
                .is_some_and(|desc| matches!(desc.VendorId, NVIDIA | AMD))
    }

    pub(crate) fn read(&self) -> Option<f32> {
        self.adapter
            .as_ref()
            .and_then(KmtAdapter::temperature)
            .or_else(|| {
                self.vendor
                    .get_or_init(|| self.open_vendor())
                    .as_ref()?
                    .temperature()
            })
    }

    fn open_vendor(&self) -> Option<VendorTemp> {
        let desc = self.main.as_ref()?;
        let address = self.adapter.as_ref().and_then(KmtAdapter::address);
        let directory = self.adapter.as_ref().and_then(KmtAdapter::driver_directory);
        match desc.VendorId {
            NVIDIA => {
                Nvml::open(directory.as_deref(), address, self.nvidia_count).map(VendorTemp::Nvml)
            }
            AMD => adl::Adl::open(directory.as_deref(), address?).map(VendorTemp::Adl),
            _ => None,
        }
    }
}

fn is_discrete(factory: &IDXCoreAdapterFactory, luid: LUID) -> Option<bool> {
    let adapter: IDXCoreAdapter = unsafe { factory.GetAdapterByLuid(&luid) }.ok()?;
    let mut integrated = 0u8; // C++ bool in the DXCore property buffer.
    unsafe {
        adapter.GetProperty(
            IsIntegrated,
            size_of::<u8>(),
            (&mut integrated as *mut u8).cast(),
        )
    }
    .ok()?;
    Some(integrated == 0)
}

struct KmtAdapter(u32);

impl KmtAdapter {
    fn open(luid: LUID) -> Option<Self> {
        let mut open = D3DKMT_OPENADAPTERFROMLUID {
            AdapterLuid: luid,
            hAdapter: 0,
        };
        let status = unsafe { D3DKMTOpenAdapterFromLuid(&mut open) };
        (status.0 >= 0 && open.hAdapter != 0).then(|| Self(open.hAdapter))
    }

    fn query<T>(&self, kind: KMTQUERYADAPTERINFOTYPE, data: &mut T) -> Option<()> {
        let mut query = D3DKMT_QUERYADAPTERINFO {
            hAdapter: self.0,
            Type: kind,
            pPrivateDriverData: (data as *mut T).cast(),
            PrivateDriverDataSize: size_of::<T>() as u32,
        };
        let status = unsafe { D3DKMTQueryAdapterInfo(&mut query) };
        (status.0 >= 0).then_some(())
    }

    fn temperature(&self) -> Option<f32> {
        let mut perf = D3DKMT_ADAPTER_PERFDATA::default();
        self.query(KMTQAITYPE_ADAPTERPERFDATA, &mut perf)?;
        kmt_celsius(perf.Temperature)
    }

    fn address(&self) -> Option<D3DKMT_ADAPTERADDRESS> {
        let mut address = D3DKMT_ADAPTERADDRESS::default();
        self.query(KMTQAITYPE_ADAPTERADDRESS, &mut address)?;
        Some(address)
    }

    fn driver_directory(&self) -> Option<PathBuf> {
        let mut info = D3DKMT_UMDFILENAMEINFO {
            Version: KMTUMDVERSION_DX11,
            ..Default::default()
        };
        self.query(KMTQAITYPE_UMDRIVERNAME, &mut info)?;
        let end = info.UmdFileName.iter().position(|&unit| unit == 0)?;
        let path = PathBuf::from(OsString::from_wide(&info.UmdFileName[..end]));
        path.parent()
            .filter(|dir| dir.is_absolute())
            .map(Path::to_path_buf)
    }
}

impl Drop for KmtAdapter {
    fn drop(&mut self) {
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: self.0 }) };
    }
}

fn kmt_celsius(value: u32) -> Option<f32> {
    // Zero commonly means the miniport does not publish temperature.
    (1..=2000).contains(&value).then_some(value as f32 / 10.0)
}

enum VendorTemp {
    Nvml(Nvml),
    Adl(adl::Adl),
}

impl VendorTemp {
    fn temperature(&self) -> Option<f32> {
        match self {
            Self::Nvml(sensor) => sensor.temperature(),
            Self::Adl(sensor) => sensor.temperature(),
        }
    }
}

type NvDevice = *mut c_void;
type NvInit = unsafe extern "C" fn() -> i32;
type NvByPci = unsafe extern "C" fn(PCSTR, *mut NvDevice) -> i32;
type NvCount = unsafe extern "C" fn(*mut u32) -> i32;
type NvByIndex = unsafe extern "C" fn(u32, *mut NvDevice) -> i32;
type NvTemperature = unsafe extern "C" fn(NvDevice, u32, *mut u32) -> i32;

struct Nvml {
    device: NvDevice,
    temperature: NvTemperature,
    shutdown: NvInit,
    dll: Dll,
}

fn driver_dll(directory: Option<&Path>, name: &str, system_name: PCWSTR) -> Option<Dll> {
    directory
        .and_then(|path| Dll::absolute(&path.join(name)))
        .or_else(|| Dll::system(system_name))
}

impl Nvml {
    fn open(
        directory: Option<&Path>,
        address: Option<D3DKMT_ADAPTERADDRESS>,
        nvidia_count: usize,
    ) -> Option<Self> {
        let dll = driver_dll(directory, "nvml.dll", w!("nvml.dll")).or_else(|| {
            Dll::absolute(&program_files()?.join(r"NVIDIA Corporation\NVSMI\nvml.dll"))
        })?;
        // The symbols use the C ABI and signatures from nvml.h.
        let (init, shutdown, temperature): (NvInit, NvInit, NvTemperature) = unsafe {
            (
                transmute(dll.symbol(s!("nvmlInit_v2"))?),
                transmute(dll.symbol(s!("nvmlShutdown"))?),
                transmute(dll.symbol(s!("nvmlDeviceGetTemperature"))?),
            )
        };
        if unsafe { init() } != 0 {
            return None;
        }
        let mut nvml = Self {
            device: std::ptr::null_mut(),
            temperature,
            shutdown,
            dll,
        };
        nvml.device = address
            .and_then(|address| nvml.device_by_pci(address))
            .or_else(|| (nvidia_count == 1).then(|| nvml.only_device()).flatten())?;
        Some(nvml)
    }

    fn device_by_pci(&self, address: D3DKMT_ADAPTERADDRESS) -> Option<NvDevice> {
        let by_pci: NvByPci =
            unsafe { transmute(self.dll.symbol(s!("nvmlDeviceGetHandleByPciBusId_v2"))?) };
        // DXGK's Windows PCI address includes bus, device, and function.
        let bus_id = CString::new(format!(
            "00000000:{:02x}:{:02x}.{:x}",
            address.BusNumber, address.DeviceNumber, address.FunctionNumber
        ))
        .ok()?;
        let mut device = std::ptr::null_mut();
        let status = unsafe { by_pci(PCSTR(bus_id.as_ptr().cast()), &mut device) };
        (status == 0 && !device.is_null()).then_some(device)
    }

    fn only_device(&self) -> Option<NvDevice> {
        let count: NvCount = unsafe { transmute(self.dll.symbol(s!("nvmlDeviceGetCount_v2"))?) };
        let mut devices = 0;
        if unsafe { count(&mut devices) } != 0 || devices != 1 {
            return None;
        }
        let by_index: NvByIndex =
            unsafe { transmute(self.dll.symbol(s!("nvmlDeviceGetHandleByIndex_v2"))?) };
        let mut device = std::ptr::null_mut();
        let status = unsafe { by_index(0, &mut device) };
        (status == 0 && !device.is_null()).then_some(device)
    }

    fn temperature(&self) -> Option<f32> {
        let mut degrees = 0;
        let status = unsafe { (self.temperature)(self.device, 0, &mut degrees) }; // NVML_TEMPERATURE_GPU
        (status == 0 && degrees <= 200).then_some(degrees as f32)
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe { (self.shutdown)() };
    }
}

mod adl;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_kmt_tenths_of_a_degree() {
        assert_eq!(kmt_celsius(615), Some(61.5));
        assert_eq!(kmt_celsius(0), None);
        assert_eq!(kmt_celsius(u32::MAX), None);
    }

    #[test]
    #[ignore = "reads live Windows GPU sensors"]
    fn live_gpu_backends() {
        let gpu = GpuTemp::open();
        let name = gpu.main.as_ref().map(|desc| {
            String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_owned()
        });
        eprintln!("DXGI: {name:?}");
        eprintln!(
            "D3DKMT: {:?}",
            gpu.adapter.as_ref().and_then(KmtAdapter::temperature)
        );
        match gpu.open_vendor() {
            Some(VendorTemp::Nvml(sensor)) => eprintln!("NVML: {:?}", sensor.temperature()),
            Some(VendorTemp::Adl(sensor)) => eprintln!("ADL: {:?}", sensor.temperature()),
            None => eprintln!("Vendor backend unavailable"),
        }
    }
}
