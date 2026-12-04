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
}

#[derive(Clone, Debug, PartialEq)]
pub enum CaptureOutcome { Copied, Saved(PathBuf), Cancelled }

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
mod render;
