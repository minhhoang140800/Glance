//! Embeds the manifest, icon and version info with windres (MinGW).
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let icon = dir.join("../assets/glance.ico");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let parts: Vec<&str> = version.split(['.', '-']).collect();
    let num = |i: usize| parts.get(i).and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
    let fwd = |p: PathBuf| p.to_string_lossy().replace('\\', "/");
    let mut rc = String::new();
    if icon.exists() { rc += &format!("1 ICON \"{}\"\n", fwd(icon.clone())); }
    rc += &format!("1 24 \"{}\"\n", fwd(dir.join("res/glance.manifest")));
    rc += &format!(
        r#"1 VERSIONINFO
FILEVERSION {a},{b},{c},0
PRODUCTVERSION {a},{b},{c},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Glance"
      VALUE "FileDescription", "Glance"
      VALUE "FileVersion", "{v}"
      VALUE "ProductName", "Glance"
      VALUE "ProductVersion", "{v}"
      VALUE "LegalCopyright", "GPL-3.0-or-later"
      VALUE "OriginalFilename", "glance.exe"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        a = num(0), b = num(1), c = num(2), v = version
    );
    let rc_path = out.join("glance.rc");
    std::fs::write(&rc_path, rc).unwrap();
    let obj = out.join("glance_res.o");
    let windres = std::env::var("WINDRES").unwrap_or_else(|_| "windres".into());
    let status = std::process::Command::new(&windres)
        .arg("-i").arg(&rc_path)
        .arg("-o").arg(&obj)
        .arg("-O").arg("coff")
        .status()
        .expect("windres not found: source scripts/env.sh");
    assert!(status.success(), "windres failed");
    println!("cargo:rustc-link-arg-bins={}", obj.display());
    println!("cargo:rerun-if-changed=res/glance.manifest");
    println!("cargo:rerun-if-changed=../assets/glance.ico");
    println!("cargo:rerun-if-changed=build.rs");
}
