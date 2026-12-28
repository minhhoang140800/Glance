use std::{collections::HashMap, ffi::c_void, mem::size_of, slice};
use windows::{
    Win32::{
        Foundation::{HMODULE, LPARAM, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::*,
        },
    },
    core::{Error, Interface, PCWSTR, Result, w},
};

use crate::geometry::Rect;

pub struct Desktop {
    pub bounds: Rect,
    pub pixels: Vec<u8>, // Top-down BGRA, opaque.
}

impl Desktop {
    pub fn area(&self) -> Rect {
        Rect::at(0, 0, self.bounds.width(), self.bounds.height())
    }
}

pub fn freeze() -> std::result::Result<Vec<Desktop>, String> {
    let mut monitors = Vec::<(HMONITOR, Rect)>::new();
    unsafe {
        if !EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut monitors as *mut _ as isize),
        )
        .as_bool()
        {
            return Err(format!("Enumerate monitors: {}", Error::from_thread()));
        }
    }
    if monitors.is_empty() {
        return Err("No desktop monitors found".into());
    }

    let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.ok();
    let mut devices: HashMap<u32, (ID3D11Device, ID3D11DeviceContext)> = HashMap::new();
    let captured = monitors
        .into_iter()
        .map(|(monitor, bounds)| {
            let duplicated = factory
                .as_ref()
                .and_then(|factory| duplicate(factory, &mut devices, monitor, bounds));
            let pixels = match duplicated {
                Some(pixels) => pixels,
                None => unsafe { bitblt(bounds).or_else(|_| bitblt_monitor(monitor, bounds)) }
                    .map_err(|err| format!("Capture monitor {bounds:?}: {err}"))?,
            };
            Ok(Desktop { bounds, pixels })
        })
        .collect::<std::result::Result<Vec<_>, String>>()?;
    Ok(vec![combine(captured)])
}

/// Stitches all captured monitors into one virtual-desktop surface so region selection can span monitors.
fn combine(mut desktops: Vec<Desktop>) -> Desktop {
    if desktops.len() == 1 {
        return desktops.pop().unwrap();
    }
    let min_x = desktops.iter().map(|d| d.bounds.left).min().unwrap_or(0);
    let min_y = desktops.iter().map(|d| d.bounds.top).min().unwrap_or(0);
    let max_x = desktops.iter().map(|d| d.bounds.right).max().unwrap_or(0);
    let max_y = desktops.iter().map(|d| d.bounds.bottom).max().unwrap_or(0);
    let total_w = (max_x - min_x).max(1) as usize;
    let total_h = (max_y - min_y).max(1) as usize;
    let mut pixels = vec![0u8; total_w * total_h * 4];
    make_opaque(&mut pixels);
    let dst_stride = total_w * 4;
    for d in desktops {
        let ox = (d.bounds.left - min_x).max(0) as usize;
        let oy = (d.bounds.top - min_y).max(0) as usize;
        let w = d.bounds.width().max(0) as usize;
        let h = d.bounds.height().max(0) as usize;
        let src_stride = w * 4;
        for y in 0..h {
            let src_start = y * src_stride;
            let dst_start = (oy + y) * dst_stride + ox * 4;
            if src_start + src_stride <= d.pixels.len() && dst_start + src_stride <= pixels.len() {
                pixels[dst_start..dst_start + src_stride]
                    .copy_from_slice(&d.pixels[src_start..src_start + src_stride]);
            }
        }
    }
    Desktop {
        bounds: Rect::new(min_x, min_y, max_x, max_y),
        pixels,
    }
}

unsafe extern "system" fn collect(
    monitor: HMONITOR,
    _: HDC,
    rect: *mut RECT,
    data: LPARAM,
) -> windows::core::BOOL {
    let monitors = &mut *(data.0 as *mut Vec<(HMONITOR, Rect)>);
    let r = *rect;
    let bounds = Rect::new(r.left, r.top, r.right, r.bottom);
    if !bounds.empty() {
        monitors.push((monitor, bounds));
    }
    true.into()
}

fn duplicate(
    factory: &IDXGIFactory1,
    devices: &mut HashMap<u32, (ID3D11Device, ID3D11DeviceContext)>,
    monitor: HMONITOR,
    bounds: Rect,
) -> Option<Vec<u8>> {
    unsafe {
        for i in 0.. {
            let adapter = factory.EnumAdapters1(i).ok()?;
            for j in 0.. {
                let Ok(output) = adapter.EnumOutputs(j) else {
                    break;
                };
                let Ok(desc) = output.GetDesc() else { continue };
                if desc.Monitor != monitor {
                    continue;
                }
                // GDI delivers already-oriented pixels for rotated monitors.
                if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY {
                    return None;
                }
                if !devices.contains_key(&i) {
                    let (mut device, mut context) = (None, None);
                    D3D11CreateDevice(
                        &adapter,
                        D3D_DRIVER_TYPE_UNKNOWN,
                        HMODULE::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )
                    .ok()?;
                    devices.insert(i, (device?, context?));
                }
                let (device, context) = devices.get(&i)?;
                return duplicate_output(device, context, &output, bounds).ok();
            }
        }
        None
    }
}

unsafe fn duplicate_output(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    output: &IDXGIOutput,
    bounds: Rect,
) -> Result<Vec<u8>> {
    let duplication = output.cast::<IDXGIOutput1>()?.DuplicateOutput(device)?;
    let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
    let mut frame = None;
    duplication.AcquireNextFrame(100, &mut info, &mut frame)?;
    let pixels = (|| {
        // A pointer-only update can arrive before the first complete desktop image.
        if info.LastPresentTime == 0 {
            return Err(Error::empty());
        }
        read_texture(
            device,
            context,
            &frame.ok_or_else(Error::empty)?.cast()?,
            bounds,
        )
    })();
    let _ = duplication.ReleaseFrame();
    pixels
}

unsafe fn read_texture(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    source: &ID3D11Texture2D,
    bounds: Rect,
) -> Result<Vec<u8>> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    source.GetDesc(&mut desc);
    if desc.Width != bounds.width() as u32
        || desc.Height != bounds.height() as u32
        || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
    {
        return Err(Error::empty());
    }

    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    let mut staging = None;
    device.CreateTexture2D(&desc, None, Some(&mut staging))?;
    let staging = staging.ok_or_else(Error::empty)?;
    let stride = desc.Width as usize * 4;
    let mut pixels = vec![0; stride * desc.Height as usize];
    context.CopyResource(&staging, source);
    let mut map = D3D11_MAPPED_SUBRESOURCE::default();
    context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
    let data = map.pData.cast::<u8>();
    for (y, row) in pixels.chunks_exact_mut(stride).enumerate() {
        row.copy_from_slice(slice::from_raw_parts(
            data.add(y * map.RowPitch as usize),
            stride,
        ));
    }
    context.Unmap(&staging, 0);
    make_opaque(&mut pixels);
    Ok(pixels)
}

unsafe fn bitblt(bounds: Rect) -> Result<Vec<u8>> {
    let screen = GetDC(None);
    if screen.0.is_null() {
        return Err(Error::from_thread());
    }
    let result = read_screen(screen, bounds);
    ReleaseDC(None, screen);
    result
}

unsafe fn bitblt_monitor(monitor: HMONITOR, bounds: Rect) -> Result<Vec<u8>> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if !GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
        return Err(Error::from_thread());
    }
    let screen = CreateDCW(w!("DISPLAY"), PCWSTR(info.szDevice.as_ptr()), None, None);
    if screen.0.is_null() {
        return Err(Error::from_thread());
    }
    let result = read_screen(screen, Rect::at(0, 0, bounds.width(), bounds.height()));
    let _ = DeleteDC(screen);
    result
}

unsafe fn read_screen(screen: HDC, bounds: Rect) -> Result<Vec<u8>> {
    let memory = CreateCompatibleDC(Some(screen));
    if memory.0.is_null() {
        return Err(Error::from_thread());
    }
    let result = read_dib(screen, memory, bounds);
    let _ = DeleteDC(memory);
    result
}

unsafe fn read_dib(screen: HDC, memory: HDC, r: Rect) -> Result<Vec<u8>> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: r.width(),
            biHeight: -r.height(),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut::<c_void>();
    let bitmap = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
    let old = SelectObject(memory, bitmap.into());
    let result = if old.0.is_null() {
        Err(Error::from_thread())
    } else {
        let blit = |operation| {
            BitBlt(
                memory,
                0,
                0,
                r.width(),
                r.height(),
                Some(screen),
                r.left,
                r.top,
                operation,
            )
        };
        let result = blit(SRCCOPY | CAPTUREBLT)
            .or_else(|_| blit(SRCCOPY))
            .map(|()| {
                let _ = GdiFlush();
                let mut pixels = slice::from_raw_parts(
                    bits.cast::<u8>(),
                    r.width() as usize * r.height() as usize * 4,
                )
                .to_vec();
                make_opaque(&mut pixels);
                pixels
            });
        SelectObject(memory, old);
        result
    };
    let _ = DeleteObject(bitmap.into());
    result
}

fn make_opaque(pixels: &mut [u8]) {
    for alpha in pixels.iter_mut().skip(3).step_by(4) {
        *alpha = 255;
    }
}
