use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, FARPROC, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

pub(crate) struct Dll(HMODULE);

impl Dll {
    pub(crate) fn system(name: PCWSTR) -> Option<Self> {
        unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .ok()
            .map(Self)
    }

    pub(crate) fn absolute(path: &Path) -> Option<Self> {
        if !path.is_absolute() {
            return None;
        }
        let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            LoadLibraryExW(
                PCWSTR(path.as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .ok()
        .map(Self)
    }

    pub(crate) fn symbol(&self, name: PCSTR) -> FARPROC {
        unsafe { GetProcAddress(self.0, name) }
    }
}

impl Drop for Dll {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

pub(crate) fn machine_path(key: PCWSTR, name: PCWSTR) -> Option<PathBuf> {
    let mut size = 0;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if status.0 != 0 || size < 2 || size % 2 != 0 {
        return None;
    }
    let mut buffer = vec![0u16; size as usize / 2];
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    let end = buffer.iter().position(|&unit| unit == 0)?;
    let path = PathBuf::from(OsString::from_wide(&buffer[..end]));
    (status.0 == 0 && path.is_absolute()).then_some(path)
}

pub(crate) fn program_files() -> Option<PathBuf> {
    use windows::core::w;
    machine_path(
        w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion"),
        w!("ProgramFilesDir"),
    )
}
