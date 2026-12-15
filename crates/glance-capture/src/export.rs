use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    ptr::copy_nonoverlapping,
    slice, thread,
    time::Duration,
};
use windows::{
    core::{w, Error, Result},
    Win32::{
        Foundation::{GlobalFree, E_FAIL, HANDLE, HGLOBAL, HWND, RPC_E_CHANGED_MODE},
        Graphics::{Direct2D::Common::D2D1_ALPHA_MODE_PREMULTIPLIED, Imaging::*},
        System::{
            Com::{StructuredStorage::*, *},
            DataExchange::*,
            Memory::*,
            SystemInformation::GetLocalTime,
        },
    },
};

use crate::{
    desktop::Desktop,
    geometry::{Point, Rect},
    render::{self, Canvas, Fonts, Graphics, Mark, Shape},
};

pub struct ComApartment(bool);

impl ComApartment {
    pub fn enter() -> Result<Self> {
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        result.ok()?;
        Ok(Self(true))
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub struct Exporter {
    wic: IWICImagingFactory,
}

impl Exporter {
    pub fn new() -> Result<Self> {
        let wic =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
        Ok(Self { wic })
    }

    pub fn flatten(
        &self,
        painter: (&Graphics, &Fonts, f32),
        desktop: &Desktop,
        selection: Rect,
        marks: &[Mark],
    ) -> Result<Image> {
        let (graphics, fonts, scale) = painter;
        let width = selection.width() as u32;
        let height = selection.height() as u32;
        let area = Rect::at(0, 0, width as i32, height as i32);
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        let source_stride = desktop.area().width() as usize * 4;
        for y in selection.top as usize..selection.bottom as usize {
            let start = y * source_stride + selection.left as usize * 4;
            pixels.extend_from_slice(&desktop.pixels[start..start + width as usize * 4]);
        }

        if marks
            .iter()
            .any(|mark| !matches!(mark.shape, Shape::Redact(_)))
        {
            unsafe {
                let wic_bitmap = self.wic.CreateBitmap(
                    width,
                    height,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapCacheOnLoad,
                )?;
                let target = graphics.d2d.CreateWicBitmapRenderTarget(
                    &wic_bitmap,
                    &render::target_properties(D2D1_ALPHA_MODE_PREMULTIPLIED),
                )?;
                let base = render::bitmap(&target, area, &pixels)?;
                let canvas = Canvas::new(&target, fonts, scale)?;
                target.BeginDraw();
                canvas.image(&base, area);
                canvas.marks(
                    marks,
                    None,
                    Point::new(-selection.left, -selection.top),
                    false,
                );
                target.EndDraw(None, None)?;
                drop(canvas);
                drop(base);
                drop(target);
                wic_bitmap.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
            }
        }

        let mut image = Image {
            width,
            height,
            pixels,
        };
        // Overwrite the cropped pixels after all blending, including along the mask edges.
        for mark in marks {
            if let Shape::Redact(mask) = mark.shape {
                image.redact(mask.offset(-selection.left, -selection.top), mark.color);
            }
        }
        Ok(image)
    }

    pub fn png(&self, image: &Image) -> Result<Vec<u8>> {
        unsafe {
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            let encoder = self
                .wic
                .CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let (mut frame, mut bag) = (None, None);
            encoder.CreateNewFrame(&mut frame, &mut bag)?;
            let frame = frame.ok_or_else(Error::empty)?;
            frame.Initialize(bag.as_ref())?;
            frame.SetSize(image.width, image.height)?;
            let mut format = GUID_WICPixelFormat32bppBGRA;
            frame.SetPixelFormat(&mut format)?;
            if format != GUID_WICPixelFormat32bppBGRA {
                return Err(Error::empty());
            }
            frame.WritePixels(image.height, image.width * 4, &image.pixels)?;
            frame.Commit()?;
            encoder.Commit()?;

            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            let memory = GetHGlobalFromStream(&stream)?;
            let data = GlobalLock(memory).cast::<u8>();
            if data.is_null() {
                return Err(Error::from_thread());
            }
            let mut bytes = slice::from_raw_parts(data, stat.cbSize as usize).to_vec();
            let _ = GlobalUnlock(memory);
            keep_png_image_chunks(&mut bytes)?;
            Ok(bytes)
        }
    }
}

fn keep_png_image_chunks(bytes: &mut Vec<u8>) -> Result<()> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(Error::new(E_FAIL, "WIC produced an invalid PNG signature"));
    }
    let (mut read, mut write) = (8, 8);
    while let Some(header) = bytes.get(read..read + 8) {
        let payload = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let Some(end) = read
            .checked_add(payload + 12)
            .filter(|end| *end <= bytes.len())
        else {
            break;
        };
        let kind = &header[4..8];
        let last = kind == b"IEND";
        if matches!(kind, b"IHDR" | b"sRGB" | b"IDAT" | b"IEND") {
            // Preserve the encoder's chunk checksums and the RGB color-space declaration.
            bytes.copy_within(read..end, write);
            write += end - read;
        }
        if last {
            bytes.truncate(write);
            return Ok(());
        }
        read = end;
    }
    Err(Error::new(E_FAIL, "WIC produced an incomplete PNG"))
}

pub struct Image {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Image {
    /// (width, height, 8-bit grey pixels) for text recognition.
    pub fn grey(&self) -> (u32, u32, Vec<u8>) {
        let grey = self.pixels.chunks_exact(4)
            .map(|p| ((p[0] as u32 * 29 + p[1] as u32 * 150 + p[2] as u32 * 77) >> 8) as u8)
            .collect();
        (self.width, self.height, grey)
    }

    /// Burns an opaque block of `color` (0xRRGGBB) into the BGRA pixels.
    fn redact(&mut self, mask: Rect, color: u32) {
        let bgra = [(color & 0xFF) as u8, ((color >> 8) & 0xFF) as u8, ((color >> 16) & 0xFF) as u8, 255];
        let r = Rect::at(0, 0, self.width as i32, self.height as i32).intersection(mask);
        if !r.empty() {
            for y in r.top as usize..r.bottom as usize {
                let start = (y * self.width as usize + r.left as usize) * 4;
                let end = start + r.width() as usize * 4;
                for pixel in self.pixels[start..end].chunks_exact_mut(4) {
                    pixel.copy_from_slice(&bgra);
                }
            }
        }
    }

    fn dib(&self) -> Vec<u8> {
        let mut dib = Vec::with_capacity(40 + self.pixels.len());
        dib.extend_from_slice(&40_u32.to_le_bytes()); // BITMAPINFOHEADER
        dib.extend_from_slice(&(self.width as i32).to_le_bytes());
        // Bottom-up: Windows clipboard history (Win+V) skips top-down DIBs.
        dib.extend_from_slice(&(self.height as i32).to_le_bytes());
        dib.extend_from_slice(&1_u16.to_le_bytes());
        dib.extend_from_slice(&32_u16.to_le_bytes());
        dib.extend_from_slice(&0_u32.to_le_bytes()); // BI_RGB
        dib.extend_from_slice(&(self.pixels.len() as u32).to_le_bytes());
        dib.extend_from_slice(&[0; 16]);
        let stride = self.width as usize * 4;
        if stride > 0 {
            for row in self.pixels.chunks_exact(stride).rev() {
                dib.extend_from_slice(row);
            }
        }
        dib
    }
}

struct GlobalBlock(HGLOBAL);

impl GlobalBlock {
    fn new(bytes: &[u8]) -> Result<Self> {
        unsafe {
            let block = Self(GlobalAlloc(GMEM_MOVEABLE, bytes.len())?);
            let data = GlobalLock(block.0).cast::<u8>();
            if data.is_null() {
                return Err(Error::from_thread());
            }
            copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
            let _ = GlobalUnlock(block.0);
            Ok(block)
        }
    }

    unsafe fn transfer(self, format: u32) -> Result<()> {
        SetClipboardData(format, Some(HANDLE(self.0 .0)))?;
        std::mem::forget(self);
        Ok(())
    }
}

impl Drop for GlobalBlock {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalFree(Some(self.0));
        }
    }
}

struct Clipboard;

impl Clipboard {
    unsafe fn open(window: HWND) -> Result<Self> {
        for attempt in 0..8 {
            match OpenClipboard(Some(window)) {
                Ok(()) => return Ok(Self),
                Err(error) if attempt == 7 => return Err(error),
                Err(_) => thread::sleep(Duration::from_millis(12)),
            }
        }
        unreachable!()
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

pub fn copy(window: HWND, image: &Image, png: &[u8]) -> Result<()> {
    const CF_DIB: u32 = 8;
    let dib = GlobalBlock::new(&image.dib())?;
    let png = GlobalBlock::new(png)?;
    unsafe {
        let format = RegisterClipboardFormatW(w!("PNG"));
        if format == 0 {
            return Err(Error::from_thread());
        }
        let _clipboard = Clipboard::open(window)?;
        EmptyClipboard()?;
        dib.transfer(CF_DIB)?;
        if let Err(error) = png.transfer(format) {
            let _ = EmptyClipboard();
            return Err(error);
        }
        Ok(())
    }
}

pub fn copy_text(window: HWND, text: &str) -> Result<()> {
    const CF_UNICODETEXT: u32 = 13;
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = unsafe { slice::from_raw_parts(units.as_ptr().cast::<u8>(), units.len() * 2) };
    let block = GlobalBlock::new(bytes)?;
    unsafe {
        let _clipboard = Clipboard::open(window)?;
        EmptyClipboard()?;
        block.transfer(CF_UNICODETEXT)
    }
}

pub fn save(dir: &Path, png: &[u8]) -> std::io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let t = unsafe { GetLocalTime() };
    let base = format!(
        "Glance {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    for sequence in 1.. {
        let filename = if sequence == 1 {
            format!("{base}.png")
        } else {
            format!("{base} ({sequence}).png")
        };
        let path = dir.join(filename);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                let result = file.write_all(png).and_then(|()| file.flush());
                drop(file);
                if result.is_err() {
                    let _ = fs::remove_file(&path);
                }
                return result.map(|()| path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    #[test]
    fn redact_uses_the_chosen_colour() {
        let mut image = super::Image { width: 4, height: 2, pixels: vec![255; 4 * 2 * 4] };
        image.redact(Rect::new(1, 0, 3, 1), 0xE5484D);
        assert_eq!(&image.pixels[4..8], &[0x4D, 0x48, 0xE5, 255]);
        assert_eq!(&image.pixels[8..12], &[0x4D, 0x48, 0xE5, 255]);
        assert_eq!(&image.pixels[0..4], &[255, 255, 255, 255]);
        assert_eq!(&image.pixels[16..20], &[255, 255, 255, 255]);
    }

    use super::*;

    #[test]
    fn redact_is_opaque_in_exported_buffer() -> Result<()> {
        let _com = ComApartment::enter()?;
        let graphics = Graphics::new()?;
        let fonts = graphics.fonts(1.0)?;
        let exporter = Exporter::new()?;
        let rect = Rect::at(0, 0, 100, 100);
        let desktop = Desktop {
            bounds: rect,
            pixels: vec![255; 100 * 100 * 4],
        };
        let marks = [
            Mark {
                color: 0xE5484D,
                shape: Shape::Line(Point::new(26, 30), Point::new(34, 30)),
            },
            Mark {
                color: 0x000000,
                shape: Shape::Redact(Rect::new(20, 20, 40, 40)),
            },
        ];
        let image = exporter.flatten((&graphics, &fonts, 1.0), &desktop, rect, &marks)?;
        let dib = image.dib();
        // Bottom-up rows (positive height), the layout clipboard history accepts.
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 100);
        assert_eq!(dib.len(), 40 + 100 * 100 * 4);
        let mut png = exporter.png(&image)?;
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let mut chunks = &png[8..];
        while !chunks.is_empty() {
            let length = u32::from_be_bytes(chunks[..4].try_into().unwrap()) as usize;
            assert!(
                matches!(&chunks[4..8], b"IHDR" | b"sRGB" | b"IDAT" | b"IEND"),
                "Unexpected PNG chunk: {:?}",
                std::str::from_utf8(&chunks[4..8])
            );
            chunks = &chunks[length + 12..];
        }
        unsafe {
            let stream = exporter.wic.CreateStream()?;
            stream.InitializeFromMemory(&mut png)?;
            let decoder = exporter.wic.CreateDecoderFromStream(
                &stream,
                std::ptr::null(),
                WICDecodeMetadataCacheOnLoad,
            )?;
            let frame = decoder.GetFrame(0)?;
            let converter = exporter.wic.CreateFormatConverter()?;
            converter.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let mut decoded = vec![0; 100 * 100 * 4];
            converter.CopyPixels(std::ptr::null(), 400, &mut decoded)?;
            for y in 0..100 {
                for x in 0..100 {
                    let start = (y * 100 + x) * 4;
                    let expected = if (20..40).contains(&x) && (20..40).contains(&y) {
                        [0, 0, 0, 255]
                    } else {
                        [255; 4]
                    };
                    let row = 40 + ((99 - y) * 100 + x) * 4;
                    assert_eq!(&dib[row..row + 4], &expected, "DIB ({x}, {y})");
                    assert_eq!(&decoded[start..start + 4], &expected, "PNG ({x}, {y})");
                }
            }
        }
        Ok(())
    }
}
