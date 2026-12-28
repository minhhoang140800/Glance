//! Turns what the user picked for a mouse profile (an .exe, a shortcut, a Steam game link) into the
//! lower-case exe names the profile matches against the foreground app.
use std::path::{Path, PathBuf};

use windows::core::{Interface, HSTRING};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

fn exe_name(p: &Path) -> String { p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default() }

/// Target and arguments of a .lnk shortcut.
fn shortcut(path: &str) -> Option<(String, String)> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
        let mut target = [0u16; 1024];
        link.GetPath(&mut target, std::ptr::null_mut(), 0).ok()?;
        let mut args = [0u16; 2048];
        let _ = link.GetArguments(&mut args);
        let s = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]);
        Some((s(&target), s(&args)))
    }
}

/// Riot's shortcuts start the Riot Client; the game runs as another exe.
fn riot_game(args: &str) -> Option<&'static [&'static str]> {
    let a = args.to_lowercase();
    if a.contains("launch-product=valorant") { return Some(&["valorant-win64-shipping.exe"]); }
    // Teamfight Tactics on PC runs in the League client.
    if a.contains("launch-product=league_of_legends") || a.contains("launch-product=teamfighttactics") { return Some(&["league of legends.exe"]); }
    None
}

/// Exes of a game folder that are not installers, crash reporters or helpers (at most 8).
fn game_exes(dir: &Path) -> Vec<String> {
    const SKIP: [&str; 26] = ["unins", "crash", "setup", "redist", "vcredist", "dxsetup", "prereq", "report", "helper", "update", "install", "easyanticheat", "battleye", "beservice",
        "cefprocess", "cefsubprocess", "dotnetfx", "cleanup", "touchup", "anticheat", "rockstar-games-launcher", "apputil", "diagnostics", "resourcecompiler", "vconsole", "start_protected_game"];
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() { if depth < 5 { stack.push((p, depth + 1)); } continue; }
            let n = exe_name(&p);
            if n.ends_with(".exe") && !SKIP.iter().any(|s| n.contains(s)) && !out.contains(&n) { out.push(n); }
        }
    }
    out.sort();
    out.truncate(8);
    out
}

/// Value of `"key"  "value"` lines in Steam's .vdf / .acf text files.
fn vdf_values<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    let k = format!("\"{key}\"");
    text.lines().filter_map(|l| {
        let l = l.trim();
        let rest = l.strip_prefix(&k)?.trim();
        rest.strip_prefix('"')?.strip_suffix('"')
    }).collect()
}

fn steam_root() -> Option<PathBuf> {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let mut buf = [0u16; 520];
    let mut n = (buf.len() * 2) as u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from("Software\\Valve\\Steam"), &HSTRING::from("SteamPath"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut n)).ok().ok()?; }
    let s = String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(0)]);
    (!s.is_empty()).then(|| PathBuf::from(s.replace('/', "\\")))
}

/// Exes of an installed Steam game.
fn steam_game(app_id: &str) -> Vec<String> {
    let Some(root) = steam_root() else { return Vec::new() };
    let mut libs = vec![root.clone()];
    if let Ok(t) = std::fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) {
        for p in vdf_values(&t, "path") { libs.push(PathBuf::from(p.replace("\\\\", "\\"))); }
    }
    for lib in libs {
        let apps = lib.join("steamapps");
        let Ok(t) = std::fs::read_to_string(apps.join(format!("appmanifest_{app_id}.acf"))) else { continue };
        if let Some(dir) = vdf_values(&t, "installdir").first() { return game_exes(&apps.join("common").join(dir)); }
    }
    Vec::new()
}

/// Lower-case exe names for a picked file; empty when nothing could be found.
pub fn exes_for(path: &str) -> Vec<String> {
    let p = Path::new(path);
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "exe" => vec![exe_name(p)],
        "lnk" => {
            let Some((target, args)) = shortcut(path) else { return Vec::new() };
            if let Some(g) = riot_game(&args) { return g.iter().map(|s| s.to_string()).collect(); }
            if target.to_lowercase().ends_with(".exe") { vec![exe_name(Path::new(&target))] } else if target.to_lowercase().ends_with(".url") { exes_for(&target) } else { Vec::new() }
        }
        "url" => {
            let text = std::fs::read_to_string(p).unwrap_or_default();
            let url = text.lines().find_map(|l| l.trim().strip_prefix("URL=")).unwrap_or("").trim().to_lowercase();
            match url.strip_prefix("steam://rungameid/") {
                Some(id) => steam_game(id.trim_end_matches('/').split(['/', '?']).next().unwrap_or("")),
                None => Vec::new(),
            }
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vdf_lines() {
        let t = "\"AppState\"\n{\n\t\"appid\"\t\t\"730\"\n\t\"installdir\"\t\t\"Counter-Strike Global Offensive\"\n}";
        assert_eq!(vdf_values(t, "installdir"), vec!["Counter-Strike Global Offensive"]);
        assert_eq!(riot_game("--launch-product=valorant --launch-patchline=live"), Some(&["valorant-win64-shipping.exe"][..]));
    }

    /// `cargo test -p glance desktop_shortcuts -- --ignored --nocapture`: what each desktop shortcut gives.
    #[test]
    #[ignore]
    fn desktop_shortcuts() {
        unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED); }
        for dir in [std::env::var("USERPROFILE").unwrap() + "\\Desktop", std::env::var("PUBLIC").unwrap() + "\\Desktop"] {
            let Ok(list) = std::fs::read_dir(&dir) else { continue };
            for e in list.flatten() {
                let p = e.path().to_string_lossy().into_owned();
                if [".lnk", ".url", ".exe"].iter().any(|x| p.to_lowercase().ends_with(x)) { println!("{:50} -> {:?}", e.file_name().to_string_lossy(), exes_for(&p)); }
            }
        }
    }
}
