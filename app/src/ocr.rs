//! Text recognition for "Copy text" in captures: Tesseract (Vietnamese + English) runs as a separate
//! process from `<install dir>\ocr` and exits when done, so Glance itself stays small.
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Longest side handed to Tesseract after upscaling.
const MAX_SIDE: u32 = 6000;
/// Longest a recognition may take (both layout passes together).
const TIMEOUT: Duration = Duration::from_secs(20);

fn dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.join("ocr");
    dir.join("tesseract.exe").is_file().then_some(dir)
}

/// Screen text is small (x-height 5-8 px) and often light on dark: make it dark on light and large.
fn prepare(width: u32, height: u32, grey: &[u8]) -> (u32, u32, Vec<u8>) {
    let mean = grey.iter().map(|&v| v as u64).sum::<u64>() / grey.len().max(1) as u64;
    let invert = mean < 128;
    let k = if height <= 300 { 3 } else if height <= 900 { 2 } else { 1 };
    let k = (1..=k).rev().find(|k| width * k <= MAX_SIDE && height * k <= MAX_SIDE).unwrap_or(1);
    let (w, h) = (width * k, height * k);
    let src = |x: u32, y: u32| {
        let v = grey[(y.min(height - 1) * width + x.min(width - 1)) as usize];
        if invert { 255 - v } else { v }
    };
    let mut out = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        // Bilinear: sample centres of the output pixels in source space.
        let fy = ((y as f32 + 0.5) / k as f32 - 0.5).max(0.0);
        let (y0, ty) = (fy as u32, fy.fract());
        for x in 0..w {
            let fx = ((x as f32 + 0.5) / k as f32 - 0.5).max(0.0);
            let (x0, tx) = (fx as u32, fx.fract());
            let top = src(x0, y0) as f32 * (1.0 - tx) + src(x0 + 1, y0) as f32 * tx;
            let bottom = src(x0, y0 + 1) as f32 * (1.0 - tx) + src(x0 + 1, y0 + 1) as f32 * tx;
            out.push((top * (1.0 - ty) + bottom * ty).round() as u8);
        }
    }
    (w, h, out)
}

/// Recognised text of the region (trimmed), or a short reason.
pub fn extract(width: u32, height: u32, grey: &[u8]) -> Result<String, String> {
    if width == 0 || height == 0 { return Err("Empty selection".into()); }
    let dir = dir().ok_or("Text recognition is not installed")?;
    let started = Instant::now();
    let (w, h, px) = prepare(width, height, grey);
    // The image goes through stdin, so the selection never lands on disk.
    let mut pgm = format!("P5\n{w} {h}\n255\n").into_bytes();
    pgm.extend_from_slice(&px);
    let pgm = std::sync::Arc::new(pgm);
    let deadline = started + TIMEOUT;
    let run = |psm: &str| -> Result<String, String> {
        let mut child = Command::new(dir.join("tesseract.exe"))
            .args(["stdin", "stdout", "-l", "vie+eng", "--psm", psm, "-c", "preserve_interword_spaces=1", "--tessdata-dir"])
            .arg(dir.join("tessdata"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Cannot start text recognition: {e}"))?;
        let stdin = child.stdin.take();
        let data = pgm.clone();
        let writer = std::thread::spawn(move || { if let Some(mut i) = stdin { let _ = i.write_all(&data); } });
        let stdout = child.stdout.take();
        let reader = std::thread::spawn(move || { let mut out = Vec::new(); if let Some(mut o) = stdout { let _ = o.read_to_end(&mut out); } out });
        // A stuck Tesseract must not keep the capture busy: stop it after the deadline.
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                _ => { let _ = child.kill(); let _ = child.wait(); let _ = writer.join(); let _ = reader.join(); return Err("Text recognition took too long".into()); }
            }
        }
        let _ = writer.join();
        let out = reader.join().unwrap_or_default();
        Ok(String::from_utf8_lossy(&out).trim_matches(|c: char| c.is_whitespace() || c == '\u{c}').to_string())
    };
    // Automatic page layout first; a single uniform block when that finds nothing (short labels).
    let mut text = String::new();
    for psm in ["3", "6"] {
        text = run(psm)?;
        if !text.is_empty() { break; }
    }
    crate::log(&format!("ocr: {width}x{height} -> {w}x{h}, {} chars in {} ms", text.chars().count(), started.elapsed().as_millis()));
    if text.is_empty() { Err("No text found".into()) } else { Ok(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_inverts_dark_and_scales_small() {
        let (w, h, px) = prepare(4, 2, &[10; 8]);
        assert_eq!((w, h), (12, 6));
        assert!(px.iter().all(|&v| v == 245));
        let (w, h, px) = prepare(2, 1000, &vec![200; 2000]);
        assert_eq!((w, h), (2, 1000));
        assert!(px.iter().all(|&v| v == 200));
    }
}
