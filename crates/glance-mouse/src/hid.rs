//! Minimal Win32 HID access: enumerate collections, open one, write output reports, read input
//! reports with a timeout, get/set feature reports. Every handle is overlapped so a read never blocks
//! longer than its timeout.
use std::ffi::c_void;
use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::HumanInterfaceDevice::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::*;
use windows::Win32::System::Threading::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coll {
    pub path: Vec<u16>,
    pub vid: u16,
    pub pid: u16,
    pub page: u16,
    pub usage: u16,
    pub in_len: u16,
    pub out_len: u16,
    pub feat_len: u16,
}

impl Coll {
    /// Interface number from the path ("...&mi_02..."), if the device is composite.
    pub fn interface(&self) -> Option<u8> {
        let s = String::from_utf16_lossy(&self.path).to_ascii_lowercase();
        let i = s.find("&mi_")?;
        u8::from_str_radix(s.get(i + 4..i + 6)?, 16).ok()
    }
}

fn hid_guid() -> GUID { unsafe { HidD_GetHidGuid() } }

/// Every HID collection present, with ids and report sizes. Collections that cannot be opened even
/// with zero access (rare) are skipped.
pub fn enumerate() -> Vec<Coll> {
    let mut out = Vec::new();
    let guid = hid_guid();
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(Some(&guid), PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE) else { return out };
        let mut i = 0;
        loop {
            let mut ifd = SP_DEVICE_INTERFACE_DATA { cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
            if SetupDiEnumDeviceInterfaces(set, None, &guid, i, &mut ifd).is_err() { break; }
            i += 1;
            let mut need = 0u32;
            let _ = SetupDiGetDeviceInterfaceDetailW(set, &ifd, None, 0, Some(&mut need), None);
            if need < 8 { continue; }
            let mut buf = vec![0u8; need as usize + 4];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(set, &ifd, Some(detail), need, None, None).is_err() { continue; }
            let p = std::ptr::addr_of!((*detail).DevicePath) as *const u16;
            let mut len = 0;
            while *p.add(len) != 0 { len += 1; }
            let mut path: Vec<u16> = std::slice::from_raw_parts(p, len).to_vec();
            path.push(0);
            if let Some(c) = describe(path) { out.push(c); }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

fn open_raw(path: &[u16], access: u32) -> Option<HANDLE> {
    unsafe {
        CreateFileW(PCWSTR(path.as_ptr()), access, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, None).ok()
    }
}

fn describe(path: Vec<u16>) -> Option<Coll> {
    let h = open_raw(&path, 0)?;
    let r = unsafe {
        let mut attr = HIDD_ATTRIBUTES { Size: std::mem::size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
        let mut pre = PHIDP_PREPARSED_DATA::default();
        let ok = HidD_GetAttributes(h, &mut attr) != 0 && HidD_GetPreparsedData(h, &mut pre) != 0;
        let mut caps = HIDP_CAPS::default();
        let got = ok && HidP_GetCaps(pre, &mut caps) == HIDP_STATUS_SUCCESS;
        if ok { let _ = HidD_FreePreparsedData(pre); }
        got.then(|| Coll {
            path,
            vid: attr.VendorID,
            pid: attr.ProductID,
            page: caps.UsagePage,
            usage: caps.Usage,
            in_len: caps.InputReportByteLength,
            out_len: caps.OutputReportByteLength,
            feat_len: caps.FeatureReportByteLength,
        })
    };
    unsafe { let _ = CloseHandle(h); }
    r
}

pub struct Dev {
    h: HANDLE,
    ev: HANDLE,
    pub coll: Coll,
}

unsafe impl Send for Dev {}

impl Drop for Dev {
    fn drop(&mut self) {
        unsafe {
            let _ = CancelIo(self.h);
            let _ = CloseHandle(self.h);
            let _ = CloseHandle(self.ev);
        }
    }
}

impl Dev {
    /// Read/write handle; falls back to zero access (feature reports only) when the collection is
    /// held exclusively (keyboards and mice are, by Windows).
    pub fn open(c: &Coll) -> Option<Dev> {
        let h = open_raw(&c.path, (GENERIC_READ | GENERIC_WRITE).0).or_else(|| open_raw(&c.path, 0))?;
        let ev = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?;
        Some(Dev { h, ev, coll: c.clone() })
    }

    fn overlapped(&self) -> OVERLAPPED {
        unsafe { let _ = ResetEvent(self.ev); }
        OVERLAPPED { hEvent: self.ev, ..Default::default() }
    }

    fn finish(&self, ov: &mut OVERLAPPED, started: windows::core::Result<()>, timeout_ms: u32) -> Option<usize> {
        let mut n = 0u32;
        unsafe {
            match started {
                Ok(()) => {}
                Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                    if WaitForSingleObject(self.ev, timeout_ms) != WAIT_OBJECT_0 {
                        let _ = CancelIoEx(self.h, Some(ov));
                        let _ = GetOverlappedResult(self.h, ov, &mut n, true);
                        return None;
                    }
                }
                Err(_) => return None,
            }
            GetOverlappedResult(self.h, ov, &mut n, false).ok()?;
        }
        Some(n as usize)
    }

    /// Writes an output report (first byte = report id), padded to the collection's report length.
    pub fn write(&self, data: &[u8]) -> bool {
        let mut buf = data.to_vec();
        if (self.coll.out_len as usize) > buf.len() { buf.resize(self.coll.out_len as usize, 0); }
        let mut ov = self.overlapped();
        let r = unsafe { WriteFile(self.h, Some(&buf), None, Some(&mut ov)) };
        if self.finish(&mut ov, r, 1000).is_some() { return true; }
        // Collections without an interrupt OUT endpoint take the report over the control pipe.
        unsafe { HidD_SetOutputReport(self.h, buf.as_ptr() as *const c_void, buf.len() as u32) != 0 }
    }

    /// One input report (with its report id), or None after `timeout_ms`.
    pub fn read(&self, timeout_ms: u32) -> Option<Vec<u8>> {
        let len = (self.coll.in_len as usize).max(1);
        let mut buf = vec![0u8; len];
        let mut ov = self.overlapped();
        let r = unsafe { ReadFile(self.h, Some(&mut buf), None, Some(&mut ov)) };
        let n = self.finish(&mut ov, r, timeout_ms)?;
        buf.truncate(n);
        Some(buf)
    }

    /// Drops input reports already queued for this handle.
    pub fn flush(&self) { unsafe { let _ = HidD_FlushQueue(self.h); } }

    pub fn set_feature(&self, data: &[u8]) -> bool {
        let mut buf = data.to_vec();
        if (self.coll.feat_len as usize) > buf.len() { buf.resize(self.coll.feat_len as usize, 0); }
        unsafe { HidD_SetFeature(self.h, buf.as_ptr() as *const c_void, buf.len() as u32) != 0 }
    }

    /// Feature report `id`; the returned buffer starts with the report id.
    pub fn get_feature(&self, id: u8) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; (self.coll.feat_len as usize).max(2)];
        buf[0] = id;
        unsafe { HidD_GetFeature(self.h, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) != 0 }.then_some(buf)
    }
}
