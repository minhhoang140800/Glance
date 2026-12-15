//! Update check and install from GitHub Releases.
//! CONTRACT (used by the app, keep stable):
use serde::Deserialize;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

mod light;
mod win;
pub use light::{LightOutcome, base_id, pack_exe, try_light_update};
use win::{Response, Sha256, TIMEOUT_MS};

pub const REPO: &str = "minhhoang140800/Glance";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub installer_url: String,
    pub sha256_url: Option<String>,
    pub light_url: Option<String>,
    pub notes: String,
    pub page_url: String,
}

/// Ok(Some) when the latest non-draft, non-prerelease release is newer than `current` (semver "0.1.0").
pub fn check_latest(current: &str) -> Result<Option<Release>, String> {
    let current = parse_version(current)?;
    let (sender, receiver) = mpsc::sync_channel(1);
    // WinHTTP's resolve/connect/send/receive timeouts apply individually.
    // Bound the time the caller waits for the complete metadata response too.
    std::thread::Builder::new()
        .spawn(move || {
            let _ = sender.send(fetch_latest(current));
        })
        .map_err(|error| format!("Start release check: {error}"))?;
    receiver
        .recv_timeout(Duration::from_millis(TIMEOUT_MS as u64))
        .map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => "GitHub release check timed out after 10 seconds",
            mpsc::RecvTimeoutError::Disconnected => "GitHub release check ended unexpectedly",
        })?
}

fn fetch_latest(current: Version) -> Result<Option<Release>, String> {
    let path = format!("/repos/{REPO}/releases/latest");
    let response = Response::get("api.github.com", &path)?;
    if response.status()? == 404 {
        return Ok(None);
    }
    parse_latest(
        &response.read_small("GitHub release metadata", 4 * 1024 * 1024)?,
        current,
    )
}

/// Downloads the installer to %TEMP%, verifies SHA-256 when a .sha256 asset exists. progress(done, total).
pub fn download(
    rel: &Release,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    let version = parse_version(&rel.version)?;
    // Checksum lines name the asset as published (Glance-Setup.exe, or versioned on old releases).
    let asset = rel.installer_url.rsplit('/').next().unwrap_or_default().to_owned();
    let name = installer_name(version);
    let expected = rel
        .sha256_url
        .as_deref()
        .map(|url| {
            let response = get_asset(url)?;
            parse_checksum(&response.read_small("SHA-256 asset", 4096)?, &asset)
        })
        .transpose()?;
    let mut response = get_asset(&rel.installer_url)?;
    response.require_ok("Installer download")?;
    let total = response.content_length();
    let destination = std::env::temp_dir().join(&name);
    let (partial, mut file) = PartialDownload::create(&destination)?;
    let mut hash = expected.map(|_| Sha256::new()).transpose()?;

    let mut done = 0;
    let mut buffer = [0; 64 * 1024];
    progress(done, total);
    loop {
        let count = response.read(&mut buffer).map_err(|err| err.to_string())?;
        if count == 0 {
            break;
        }
        let bytes = &buffer[..count];
        file.write_all(bytes)
            .map_err(|err| format!("Write installer: {err}"))?;
        if let Some(hash) = &mut hash {
            hash.update(bytes)?;
        }
        done += count as u64;
        progress(done, total);
    }
    if done == 0 || total.is_some_and(|total| total != done) {
        return Err("Installer download is empty or incomplete".into());
    }
    if let (Some(hash), Some(expected)) = (hash, expected) {
        verify_checksum(hash, expected)?;
    }
    file.sync_all()
        .map_err(|err| format!("Flush installer: {err}"))?;
    drop(file);
    fs::rename(&partial.0, &destination)
        .map_err(|err| format!("Save verified installer: {err}"))?;
    Ok(destination)
}

/// Starts the installer silently; it closes Glance, upgrades in place and starts Glance again.
/// The caller exits right after Ok.
pub fn launch_installer(path: &Path) -> Result<(), String> {
    Command::new(path)
        .args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/CLOSEAPPLICATIONS",
            // No /TASKS: with UsePreviousTasks=yes a silent upgrade keeps the user's earlier choices.
            "/NOCHECK",
        ])
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("Start installer {}: {error}", path.display()))
}

type Version = [u64; 3];

fn parse_version(version: &str) -> Result<Version, String> {
    let invalid = || {
        format!(
            "Invalid release version {version:?}, expected vMAJOR.MINOR.PATCH or MAJOR.MINOR.PATCH"
        )
    };
    let mut parts = version.strip_prefix('v').unwrap_or(version).split('.');
    let mut parsed = [0; 3];
    for number in &mut parsed {
        let part = parts.next().ok_or_else(&invalid)?;
        if part.is_empty()
            || (part.starts_with('0') && part.len() > 1)
            || !part.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(invalid());
        }
        *number = part.parse().map_err(|_| invalid())?;
    }
    if parts.next().is_some() {
        return Err(invalid());
    }
    Ok(parsed)
}

pub const STABLE_INSTALLER: &str = "Glance-Setup.exe";

fn installer_name([major, minor, patch]: Version) -> String {
    format!("Glance-Setup-{major}.{minor}.{patch}.exe")
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

fn parse_latest(json: &[u8], current: Version) -> Result<Option<Release>, String> {
    let release: GitHubRelease = serde_json::from_slice(json)
        .map_err(|err| format!("Invalid GitHub release JSON: {err}"))?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let version = parse_version(&release.tag_name)?;
    if version <= current {
        return Ok(None);
    }

    let find_asset = |name: &str| {
        release
            .assets
            .iter()
            .find(|asset| asset.name == name)
            .map(|asset| asset.browser_download_url.clone())
    };
    // Current releases ship one version-less "Glance-Setup.exe"; older ones were versioned.
    let versioned = installer_name(version);
    let name = if find_asset(STABLE_INSTALLER).is_some() { STABLE_INSTALLER.to_owned() } else { versioned };
    let installer_url = find_asset(&name)
        .ok_or_else(|| format!("GitHub release {} has no {name} asset", release.tag_name))?;
    let sha256_url = find_asset(&format!("{name}.sha256"));
    let light_url = find_asset("Glance-Update.json").filter(|url| asset_path(url).is_ok());
    asset_path(&installer_url)?;
    if let Some(url) = &sha256_url {
        asset_path(url)?;
    }
    Ok(Some(Release {
        version: release.tag_name.trim_start_matches('v').to_owned(),
        installer_url,
        sha256_url,
        light_url,
        notes: release.body.unwrap_or_default(),
        page_url: release.html_url,
    }))
}

fn asset_path(url: &str) -> Result<&str, String> {
    let prefix = format!("/{REPO}/releases/download/");
    let path = url
        .strip_prefix("https://github.com")
        .filter(|path| path.starts_with(&prefix) && !path.contains(['\0', '\r', '\n', '\\']));
    path.ok_or_else(|| format!("Invalid GitHub release asset URL: {url:?}"))
}

fn get_asset(url: &str) -> Result<Response, String> {
    Response::get("github.com", asset_path(url)?)
}

fn parse_checksum(contents: &[u8], installer: &str) -> Result<[u8; 32], String> {
    let text = std::str::from_utf8(contents).map_err(|_| "SHA-256 asset must be UTF-8")?;
    let text = text.trim_start_matches('\u{feff}').trim();
    let (digest, filename) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let filename = filename.trim_start().trim_start_matches('*');
    if !filename.is_empty() && filename != installer {
        return Err("Invalid SHA-256 asset for this installer".into());
    }
    parse_digest(digest).map_err(|_| "Invalid SHA-256 asset for this installer".into())
}

fn parse_digest(digest: &str) -> Result<[u8; 32], String> {
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Invalid SHA-256 digest".into());
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digest[index * 2..index * 2 + 2], 16)
            .map_err(|_| "Invalid SHA-256 digest")?;
    }
    Ok(bytes)
}

fn verify_checksum(hash: Sha256, expected: [u8; 32]) -> Result<(), String> {
    if hash.finish()? != expected {
        return Err("Installer SHA-256 mismatch".into());
    }
    Ok(())
}

// Keep incomplete or unverified bytes separate from the final executable.
struct PartialDownload(PathBuf);

impl PartialDownload {
    fn create(destination: &Path) -> Result<(Self, fs::File), String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = destination.with_extension(format!("exe.{}.{id}.part", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((Self(path), file)),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(format!("Create temporary installer: {err}")),
            }
        }
    }
}

impl Drop for PartialDownload {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests;
