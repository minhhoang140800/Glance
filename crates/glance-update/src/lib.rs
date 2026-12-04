//! Update check and install from GitHub Releases.
//! CONTRACT (used by the app, keep stable):
use std::path::PathBuf;

pub const REPO: &str = "minhhoang140800/Glance";

#[derive(Clone, Debug, PartialEq)]
pub struct Release { pub version: String, pub installer_url: String, pub sha256_url: Option<String>, pub notes: String, pub page_url: String }

/// Ok(Some) when the latest non-draft, non-prerelease release is newer than `current` (semver "0.1.0").
pub fn check_latest(current: &str) -> Result<Option<Release>, String> { let _ = current; Ok(None) }

/// Downloads the installer to %TEMP%, verifies SHA-256 when a .sha256 asset exists. progress(done, total).
pub fn download(rel: &Release, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<PathBuf, String> { let _ = (rel, progress); Err("not implemented".into()) }

/// Starts the installer silently; it closes Glance, upgrades in place and starts Glance again.
/// The caller exits right after Ok.
pub fn launch_installer(path: &std::path::Path) -> Result<(), String> { let _ = path; Err("not implemented".into()) }
