//! Region capture with annotation (pen, line, arrow, rectangle, text, redact, color, undo).
//! CONTRACT (used by the app, keep stable):
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct CaptureOptions {
    /// Default annotation color, 0xRRGGBB. Glance uses red 0xE5484D.
    pub default_color: u32,
    /// Accent for the selection frame and active tool, 0xRRGGBB (mint 0x72DDB5).
    pub accent: u32,
    /// Folder for Ctrl+S (created if missing).
    pub save_dir: PathBuf,
    /// Scan mode: drag over a QR code, its text is copied as soon as it is read.
    pub qr_only: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CaptureOutcome {
    Copied,
    Saved(PathBuf),
    QrCopied(String),
    /// "Copy text": the selection (with marks and redactions) as 8-bit grey, row by row, for OCR.
    Text { width: u32, height: u32, grey: Vec<u8> },
    Cancelled,
}

/// Freezes all monitors, lets the user select and annotate, returns when done.
/// Blocking: creates its windows on the calling thread and pumps its own message loop,
/// so call it from a dedicated thread.
pub fn run(opts: &CaptureOptions) -> Result<CaptureOutcome, String> {
    overlay::run(opts)
}

mod desktop;
mod export;
mod geometry;
mod overlay;
mod qr;
mod render;
