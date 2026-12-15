use super::{get_asset, parse_digest, Release, Sha256};
use serde::Deserialize;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use windows::core::w;
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::Storage::Compression::*;
use windows::Win32::System::Registry::*;

const MAX_PACK: usize = 32 * 1024 * 1024;
const MAX_EXE: usize = 64 * 1024 * 1024;

pub fn base_id(redist_dir: &Path, iss_path: &Path) -> Result<String, String> {
    let mut files = vec![("glance.iss".into(), iss_path.to_owned())];
    collect_files(redist_dir, "", &mut files)
        .map_err(|err| format!("Read redistributables {}: {err}", redist_dir.display()))?;
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));

    let mut base = Sha256::new()?;
    let mut buffer = [0; 64 * 1024];
    for (name, path) in files {
        let file_error = |err| format!("Read {}: {err}", path.display());
        let mut file = File::open(&path).map_err(file_error)?;
        let mut hash = Sha256::new()?;
        loop {
            let count = file.read(&mut buffer).map_err(file_error)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count])?;
        }
        base.update(format!("{name}\n{}\n", hex(hash.finish()?)).as_bytes())?;
    }
    Ok(hex(base.finish()?))
}

fn collect_files(
    dir: &Path,
    prefix: &str,
    files: &mut Vec<(String, std::path::PathBuf)>,
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| io::Error::other("Invalid redistributable filename"))?
            .to_lowercase();
        let kind = entry.file_type()?;
        if kind.is_dir() && name != ".download" {
            collect_files(&entry.path(), &format!("{prefix}{name}/"), files)?;
        } else if kind.is_file() {
            files.push((format!("{prefix}{name}"), entry.path()));
        }
    }
    Ok(())
}

fn hex(digest: [u8; 32]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn pack_exe(input: &Path, output: &Path) -> Result<(), String> {
    let mut exe = Vec::new();
    File::open(input)
        .and_then(|file| file.take((MAX_EXE + 1) as u64).read_to_end(&mut exe))
        .map_err(|err| format!("Read {}: {err}", input.display()))?;
    if !(1..=MAX_EXE).contains(&exe.len()) {
        return Err("Executable size is out of range".into());
    }
    fs::write(output, compress(&exe)?).map_err(|err| format!("Write {}: {err}", output.display()))
}

pub(super) fn compress(exe: &[u8]) -> Result<Vec<u8>, String> {
    let mut handle = COMPRESSOR_HANDLE::default();
    unsafe { CreateCompressor(COMPRESS_ALGORITHM_LZMS, None, &mut handle) }
        .map_err(|err| format!("Create LZMS compressor: {err}"))?;
    let result = (|| {
        let input = Some(exe.as_ptr().cast());
        let mut size = 0;
        match unsafe { Compress(handle, input, exe.len(), None, 0, &mut size) } {
            Err(err) if err.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => {}
            Err(err) => return Err(format!("Measure LZMS pack: {err}")),
            Ok(()) => return Err("Unexpected empty LZMS pack".into()),
        }
        if !(1..=MAX_PACK).contains(&size) {
            return Err("Compressed executable size is out of range".into());
        }
        let mut packed = vec![0; size];
        let output = Some(packed.as_mut_ptr().cast());
        unsafe { Compress(handle, input, exe.len(), output, packed.len(), &mut size) }
            .map_err(|err| format!("Compress executable: {err}"))?;
        packed.truncate(size);
        Ok(packed)
    })();
    let _ = unsafe { CloseCompressor(handle) };
    result
}

pub(super) fn decompress(pack: &[u8], exe_size: usize) -> Result<Vec<u8>, String> {
    if !(1..=MAX_EXE).contains(&exe_size) {
        return Err("Executable size is out of range".into());
    }
    let mut exe = vec![0; exe_size];
    let mut size = 0;
    let mut handle = DECOMPRESSOR_HANDLE::default();
    unsafe { CreateDecompressor(COMPRESS_ALGORITHM_LZMS, None, &mut handle) }
        .map_err(|err| format!("Create LZMS decompressor: {err}"))?;
    let result = unsafe {
        Decompress(
            handle,
            Some(pack.as_ptr().cast()),
            pack.len(),
            Some(exe.as_mut_ptr().cast()),
            exe.len(),
            Some(&mut size),
        )
    };
    let _ = unsafe { CloseDecompressor(handle) };
    result.map_err(|err| format!("Decompress executable: {err}"))?;
    if size != exe_size {
        return Err("Decompressed executable size mismatch".into());
    }
    Ok(exe)
}

#[derive(Debug)]
pub enum LightOutcome {
    Ineligible(&'static str),
    Updated { registry_error: Option<String> },
}

#[derive(Deserialize, Debug)]
pub(super) struct Manifest {
    pub(super) version: String,
    pub(super) base: String,
    pub(super) pack: String,
    pub(super) pack_sha256: String,
    pub(super) exe_sha256: String,
    pub(super) exe_size: usize,
}

pub(super) fn parse_manifest(data: &[u8], version: &str) -> Result<Manifest, String> {
    let manifest: Manifest = serde_json::from_slice(data)
        .map_err(|err| format!("Invalid light update manifest: {err}"))?;
    if manifest.version != version {
        return Err("Light update version mismatch".into());
    }
    parse_digest(&manifest.base)?;
    parse_digest(&manifest.pack_sha256)?;
    parse_digest(&manifest.exe_sha256)?;
    if !(1..=MAX_EXE).contains(&manifest.exe_size) {
        return Err("Executable size is out of range".into());
    }
    if manifest.pack.is_empty()
        || matches!(manifest.pack.as_str(), "." | "..")
        || !manifest
            .pack
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    {
        return Err("Invalid light update pack name".into());
    }
    Ok(manifest)
}

pub(super) fn verify(data: &[u8], digest: &str, description: &str) -> Result<(), String> {
    let mut hash = Sha256::new()?;
    hash.update(data)?;
    if hash.finish()? != parse_digest(digest)? {
        return Err(format!("{description} SHA-256 mismatch"));
    }
    Ok(())
}

pub fn try_light_update(
    release: &Release,
    exe_path: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<LightOutcome, String> {
    let Some(url) = &release.light_url else {
        return Ok(LightOutcome::Ineligible("manifest is missing"));
    };
    let data = get_asset(url)?.read_small("light update manifest", 4096)?;
    let manifest = parse_manifest(&data, &release.version)?;
    let dir = exe_path
        .parent()
        .ok_or("Executable has no parent directory")?;
    match fs::read_to_string(dir.join("base.id")) {
        Ok(id) if id.trim() == manifest.base => {}
        Ok(_) => return Ok(LightOutcome::Ineligible("base id differs")),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(LightOutcome::Ineligible("base.id is missing"));
        }
        Err(err) => return Err(format!("Read base.id: {err}")),
    }

    let (release_dir, _) = url.rsplit_once('/').ok_or("Invalid manifest URL")?;
    let pack = download_pack(&format!("{release_dir}/{}", manifest.pack), progress)?;
    verify(&pack, &manifest.pack_sha256, "Light update pack")?;
    let exe = decompress(&pack, manifest.exe_size)?;
    verify(&exe, &manifest.exe_sha256, "Light update executable")?;
    replace_exe(exe_path, dir, &exe)?;
    Ok(LightOutcome::Updated {
        registry_error: set_display_version(&release.version).err(),
    })
}

fn download_pack(url: &str, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<Vec<u8>, String> {
    let mut response = get_asset(url)?;
    response.require_ok("Light update pack download")?;
    let total = response.content_length();
    if total.is_some_and(|size| size > MAX_PACK as u64) {
        return Err("Light update pack exceeds 32 MiB".into());
    }
    let mut data = Vec::new();
    let mut buffer = [0; 64 * 1024];
    progress(0, total);
    loop {
        let count = response.read(&mut buffer).map_err(|err| err.to_string())?;
        if count == 0 {
            break;
        }
        if data.len() + count > MAX_PACK {
            return Err("Light update pack exceeds 32 MiB".into());
        }
        data.extend_from_slice(&buffer[..count]);
        progress(data.len() as u64, total);
    }
    if data.is_empty() || total.is_some_and(|size| size != data.len() as u64) {
        return Err("Light update pack is empty or incomplete".into());
    }
    Ok(data)
}

fn replace_exe(exe_path: &Path, dir: &Path, exe: &[u8]) -> Result<(), String> {
    let new = dir.join("glance.exe.new");
    let old = dir.join("glance.exe.old");
    // A leftover from an interrupted update.
    let _ = fs::remove_file(&new);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&new)
        .map_err(|err| format!("Create glance.exe.new: {err}"))?;
    let saved = file.write_all(exe).and_then(|()| file.sync_all());
    drop(file);

    let result = (|| {
        saved.map_err(|err| format!("Save glance.exe.new: {err}"))?;
        match fs::remove_file(&old) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("Remove previous glance.exe.old: {err}")),
        }
        fs::rename(exe_path, &old).map_err(|err| format!("Back up executable: {err}"))?;
        if let Err(err) = fs::rename(&new, exe_path) {
            fs::rename(&old, exe_path).map_err(|restore| {
                format!("Replace executable: {err}. Restore backup: {restore}")
            })?;
            return Err(format!("Replace executable: {err}"));
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(new);
    }
    result
}

fn set_display_version(version: &str) -> Result<(), String> {
    let mut key = HKEY::default();
    let value: Vec<u8> = version
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{2A550C96-9395-42AC-94B7-93EC64C15126}_is1"),
            None,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            &mut key,
        ).ok().map_err(|err| format!("Open uninstall registry key: {err}"))?;
        let result = RegSetValueExW(key, w!("DisplayVersion"), None, REG_SZ, Some(&value));
        let _ = RegCloseKey(key);
        result
            .ok()
            .map_err(|err| format!("Set DisplayVersion: {err}"))
    }
}
