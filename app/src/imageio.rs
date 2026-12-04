//! Image file decoding through WIC (snippets).
use windows::core::PCWSTR;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::*;

/// Decodes any WIC-supported image to top-down BGRA (straight alpha). Limits huge images to 64 MP.
pub fn load_bgra(path: &str) -> Result<(usize, usize, Vec<u8>), String> {
    let f = crate::gfx::factories();
    let w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let dec = f.wic.CreateDecoderFromFilename(PCWSTR(w.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).map_err(|e| format!("Cannot read image: {e}"))?;
        let frame = dec.GetFrame(0).map_err(|e| e.to_string())?;
        let conv = f.wic.CreateFormatConverter().map_err(|e| e.to_string())?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut).map_err(|e| e.to_string())?;
        let (mut iw, mut ih) = (0u32, 0u32);
        conv.GetSize(&mut iw, &mut ih).map_err(|e| e.to_string())?;
        if iw == 0 || ih == 0 || (iw as u64 * ih as u64) > 64_000_000 { return Err("Image is empty or too large".into()); }
        let mut buf = vec![0u8; iw as usize * ih as usize * 4];
        conv.CopyPixels(std::ptr::null(), iw * 4, &mut buf).map_err(|e| e.to_string())?;
        Ok((iw as usize, ih as usize, buf))
    }
}

/// Decodes an in-memory image (embedded PNG) and scales it to `size` x `size`, top-down BGRA.
pub fn load_bgra_mem(bytes: &[u8], size: u32) -> Option<Vec<u8>> {
    let f = crate::gfx::factories();
    unsafe {
        let stream = f.wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let dec = f.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let scaler = f.wic.CreateBitmapScaler().ok()?;
        scaler.Initialize(&frame, size, size, WICBitmapInterpolationModeHighQualityCubic).ok()?;
        let conv = f.wic.CreateFormatConverter().ok()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut).ok()?;
        let mut buf = vec![0u8; (size * size * 4) as usize];
        conv.CopyPixels(std::ptr::null(), size * 4, &mut buf).ok()?;
        Some(buf)
    }
}
