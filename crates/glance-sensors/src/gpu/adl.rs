use super::{driver_dll, Dll};
use std::ffi::c_void;
use std::mem::transmute;
use std::path::Path;
use windows::core::{s, w};
use windows::Wdk::Graphics::Direct3D::D3DKMT_ADAPTERADDRESS;

type Context = *mut c_void;
type Alloc = unsafe extern "system" fn(i32) -> *mut c_void;
type Create = unsafe extern "C" fn(Alloc, i32, *mut Context) -> i32;
type Destroy = unsafe extern "C" fn(Context) -> i32;
type Count = unsafe extern "C" fn(Context, *mut i32) -> i32;
type Info = unsafe extern "C" fn(Context, *mut AdapterInfo, i32) -> i32;
type OverdriveN = unsafe extern "C" fn(Context, i32, i32, *mut i32) -> i32;
type Overdrive6 = unsafe extern "C" fn(Context, i32, *mut i32) -> i32;
type Overdrive5 = unsafe extern "C" fn(Context, i32, i32, *mut AdlTemperature) -> i32;

const ADL_MAX_PATH: usize = 256;

#[repr(C)]
#[derive(Clone, Copy)]
struct AdapterInfo {
    size: i32,
    index: i32,
    udid: [u8; ADL_MAX_PATH],
    bus: i32,
    device: i32,
    function: i32,
    vendor_id: i32,
    adapter_name: [u8; ADL_MAX_PATH],
    display_name: [u8; ADL_MAX_PATH],
    present: i32,
    exists: i32,
    driver_path: [u8; ADL_MAX_PATH],
    driver_path_ext: [u8; ADL_MAX_PATH],
    pnp_string: [u8; ADL_MAX_PATH],
    os_display_index: i32,
}

#[repr(C)]
struct AdlTemperature {
    size: i32,
    millidegrees: i32,
}

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
}

unsafe extern "system" fn allocate(size: i32) -> *mut c_void {
    match usize::try_from(size) {
        Ok(size) => unsafe { malloc(size) },
        Err(_) => std::ptr::null_mut(),
    }
}

pub(super) struct Adl {
    context: Context,
    index: i32,
    destroy: Destroy,
    odn: Option<OverdriveN>,
    od6: Option<Overdrive6>,
    od5: Option<Overdrive5>,
    _dll: Dll,
}

impl Adl {
    pub(super) fn open(directory: Option<&Path>, address: D3DKMT_ADAPTERADDRESS) -> Option<Self> {
        let dll = driver_dll(directory, "atiadlxx.dll", w!("atiadlxx.dll"))?;
        // Signatures and Windows structures from the AMD ADL SDK.
        let (create, destroy, count, info): (Create, Destroy, Count, Info) = unsafe {
            (
                transmute(dll.symbol(s!("ADL2_Main_Control_Create"))?),
                transmute(dll.symbol(s!("ADL2_Main_Control_Destroy"))?),
                transmute(dll.symbol(s!("ADL2_Adapter_NumberOfAdapters_Get"))?),
                transmute(dll.symbol(s!("ADL2_Adapter_AdapterInfo_Get"))?),
            )
        };
        let mut context = std::ptr::null_mut();
        if unsafe { create(allocate, 1, &mut context) } != 0 || context.is_null() {
            return None;
        }

        let mut adl = Self {
            context,
            index: -1,
            destroy,
            odn: unsafe { transmute(dll.symbol(s!("ADL2_OverdriveN_Temperature_Get"))) },
            od6: unsafe { transmute(dll.symbol(s!("ADL2_Overdrive6_Temperature_Get"))) },
            od5: unsafe { transmute(dll.symbol(s!("ADL2_Overdrive5_Temperature_Get"))) },
            _dll: dll,
        };
        let mut adapters = 0;
        if unsafe { count(context, &mut adapters) } != 0 || !(1..=256).contains(&adapters) {
            return None;
        }
        // All fields in the Windows AdapterInfo ABI are integers or integer arrays.
        let mut row: AdapterInfo = unsafe { std::mem::zeroed() };
        row.size = size_of::<AdapterInfo>() as i32;
        let mut rows = vec![row; adapters as usize];
        if unsafe { info(context, rows.as_mut_ptr(), row.size * adapters) } != 0 {
            return None;
        }
        adl.index = rows
            .iter()
            .find(|row| {
                row.index >= 0
                    && row.bus as u32 == address.BusNumber
                    && row.device as u32 == address.DeviceNumber
                    && row.function as u32 == address.FunctionNumber
            })?
            .index;
        Some(adl)
    }

    pub(super) fn temperature(&self) -> Option<f32> {
        self.odn
            .and_then(|read| {
                let mut value = 0;
                let status = unsafe { read(self.context, self.index, 1, &mut value) }; // GPU edge
                millidegrees(status, value)
            })
            .or_else(|| {
                let mut value = 0;
                let status = unsafe { self.od6?(self.context, self.index, &mut value) };
                millidegrees(status, value)
            })
            .or_else(|| {
                let mut value = AdlTemperature {
                    size: size_of::<AdlTemperature>() as i32,
                    millidegrees: 0,
                };
                let status = unsafe { self.od5?(self.context, self.index, 0, &mut value) };
                millidegrees(status, value.millidegrees)
            })
    }
}

impl Drop for Adl {
    fn drop(&mut self) {
        unsafe { (self.destroy)(self.context) };
    }
}

fn millidegrees(status: i32, value: i32) -> Option<f32> {
    (status == 0 && (1..=200_000).contains(&value)).then_some(value as f32 / 1000.0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn converts_adl_millidegrees() {
        assert_eq!(super::millidegrees(0, 61_500), Some(61.5));
        assert_eq!(super::millidegrees(-1, 61_500), None);
        assert_eq!(super::millidegrees(0, 0), None);
    }
}
