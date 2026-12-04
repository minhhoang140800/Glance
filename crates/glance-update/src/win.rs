use std::ffi::c_void;
use std::io::{self, Read};
use std::ptr::{null, null_mut, NonNull};
use windows::core::{w, HRESULT, PCWSTR};
use windows::Win32::Foundation::NTSTATUS;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::*;

pub(super) const TIMEOUT_MS: i32 = 10_000;
const CLIENT_CERT_NO_PRIVATE_KEY: HRESULT =
    HRESULT::from_components(1, 7, ERROR_WINHTTP_CLIENT_CERT_NO_PRIVATE_KEY);

struct Handle(NonNull<c_void>);

impl Handle {
    fn new(handle: *mut c_void, operation: &str) -> Result<Self, String> {
        NonNull::new(handle)
            .map(Self)
            .ok_or_else(|| format!("{operation}: {}", io::Error::last_os_error()))
    }

    fn raw(&self) -> *mut c_void {
        self.0.as_ptr()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.raw()) };
    }
}

pub(super) struct Response {
    // Close the child handles before their parents.
    request: Handle,
    _connection: Handle,
    _session: Handle,
}

impl Response {
    pub(super) fn get(host: &str, path: &str) -> Result<Self, String> {
        let host: Vec<u16> = host.encode_utf16().chain([0]).collect();
        let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
        unsafe {
            let session = Handle::new(
                WinHttpOpen(
                    w!("Glance-Updater"),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                ),
                "Open WinHTTP session",
            )?;
            WinHttpSetTimeouts(
                session.raw(),
                TIMEOUT_MS,
                TIMEOUT_MS,
                TIMEOUT_MS,
                TIMEOUT_MS,
            )
            .map_err(|error| format!("Set WinHTTP timeouts: {error}"))?;
            let connection = Handle::new(
                WinHttpConnect(session.raw(), PCWSTR(host.as_ptr()), 443, 0),
                "Connect to GitHub",
            )?;
            let request = Handle::new(
                WinHttpOpenRequest(
                    connection.raw(),
                    w!("GET"),
                    PCWSTR(path.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    null(),
                    WINHTTP_FLAG_SECURE,
                ),
                "Open GitHub HTTPS request",
            )?;
            WinHttpSetOption(
                Some(request.raw()),
                WINHTTP_OPTION_DISABLE_FEATURE,
                Some(&WINHTTP_DISABLE_COOKIES.to_ne_bytes()),
            )
            .map_err(|error| format!("Disable WinHTTP cookies: {error}"))?;
            WinHttpSetOption(
                Some(request.raw()),
                WINHTTP_OPTION_AUTOLOGON_POLICY,
                Some(&WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH.to_ne_bytes()),
            )
            .map_err(|error| format!("Disable WinHTTP automatic sign-in: {error}"))?;
            WinHttpSendRequest(request.raw(), None, None, 0, 0, 0)
                .map_err(|error| {
                    if error.code() == CLIENT_CERT_NO_PRIVATE_KEY {
                        format!("Send GitHub HTTPS request: Windows cannot access the TLS client certificate's private key ({error})")
                    } else {
                        format!("Send GitHub HTTPS request: {error}")
                    }
                })?;
            WinHttpReceiveResponse(request.raw(), null_mut())
                .map_err(|error| format!("Receive GitHub HTTPS response: {error}"))?;
            Ok(Self {
                request,
                _connection: connection,
                _session: session,
            })
        }
    }

    pub(super) fn status(&self) -> Result<u32, String> {
        let mut status = 0u32;
        unsafe {
            WinHttpQueryHeaders(
                self.request.raw(),
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&mut status as *mut u32).cast()),
                &mut 4,
                null_mut(),
            )
        }
        .map_err(|error| format!("Read GitHub HTTP status: {error}"))?;
        Ok(status)
    }

    pub(super) fn content_length(&self) -> Option<u64> {
        // Query the decimal header text so lengths over 4 GiB work on Windows 10 as well.
        let mut value = [0u16; 21];
        let mut size = std::mem::size_of_val(&value) as u32;
        unsafe {
            WinHttpQueryHeaders(
                self.request.raw(),
                WINHTTP_QUERY_CONTENT_LENGTH,
                PCWSTR::null(),
                Some(value.as_mut_ptr().cast()),
                &mut size,
                null_mut(),
            )
        }
        .ok()?;
        String::from_utf16(&value[..size as usize / 2])
            .ok()?
            .parse()
            .ok()
    }

    pub(super) fn require_ok(&self, operation: &str) -> Result<(), String> {
        match self.status()? {
            200 => Ok(()),
            status => Err(format!("{operation}: GitHub returned HTTP {status}")),
        }
    }

    pub(super) fn read_small(self, description: &str, limit: u64) -> Result<Vec<u8>, String> {
        self.require_ok(description)?;
        let mut data = Vec::new();
        self.take(limit + 1)
            .read_to_end(&mut data)
            .map_err(|error| format!("Read {description}: {error}"))?;
        if data.len() as u64 > limit {
            return Err(format!("{description} exceeds {limit} bytes"));
        }
        Ok(data)
    }
}

impl Read for Response {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut count = 0;
        let size = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        unsafe {
            WinHttpReadData(
                self.request.raw(),
                buffer.as_mut_ptr().cast(),
                size,
                &mut count,
            )
        }
        .map_err(|error| io::Error::other(format!("Read WinHTTP body: {error}")))?;
        Ok(count as usize)
    }
}

pub(super) struct Sha256(BCRYPT_HASH_HANDLE);

impl Sha256 {
    pub(super) fn new() -> Result<Self, String> {
        let mut hash = BCRYPT_HASH_HANDLE::default();
        crypto_status("Create SHA-256 hash", unsafe {
            BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut hash, None, None, 0)
        })?;
        Ok(Self(hash))
    }

    pub(super) fn update(&mut self, data: &[u8]) -> Result<(), String> {
        crypto_status("Hash installer data", unsafe {
            BCryptHashData(self.0, data, 0)
        })
    }

    pub(super) fn finish(self) -> Result<[u8; 32], String> {
        let mut digest = [0; 32];
        crypto_status("Finish SHA-256 hash", unsafe {
            BCryptFinishHash(self.0, &mut digest, 0)
        })?;
        Ok(digest)
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        let _ = unsafe { BCryptDestroyHash(self.0) };
    }
}

fn crypto_status(operation: &str, status: NTSTATUS) -> Result<(), String> {
    if status.0 < 0 {
        return Err(format!("{operation}: NTSTATUS 0x{:08X}", status.0 as u32));
    }
    Ok(())
}
