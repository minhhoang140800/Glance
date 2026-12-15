use super::*;
use super::light::{compress, decompress, parse_manifest, verify};
use serde_json::json;

const BASE_URL: &str = "https://github.com/minhhoang140800/Glance/releases/download/v1.2.3/";

fn sample_release() -> serde_json::Value {
    json!({
        "tag_name": "v1.2.3",
        "html_url": "https://github.com/minhhoang140800/Glance/releases/tag/v1.2.3",
        "body": "Release notes",
        "draft": false,
        "prerelease": false,
        "assets": [
            { "name": "Glance-Setup-1.2.2.exe", "browser_download_url": "ignored" },
            { "name": "Glance-Setup-1.2.2.exe.sha256", "browser_download_url": "ignored" },
            { "name": "Glance-Setup-1.2.3.exe.sha256", "browser_download_url": format!("{BASE_URL}Glance-Setup-1.2.3.exe.sha256") },
            { "name": "Glance-Setup-1.2.3.exe", "browser_download_url": format!("{BASE_URL}Glance-Setup-1.2.3.exe") }
        ]
    })
}

fn parse_sample(value: &serde_json::Value, current: &str) -> Result<Option<Release>, String> {
    parse_latest(
        &serde_json::to_vec(value).unwrap(),
        parse_version(current).unwrap(),
    )
}

#[test]
fn compares_stable_versions_numerically() {
    assert!(parse_version("v0.10.0").unwrap() > parse_version("0.9.99").unwrap());
    assert!(parse_version("2.0.0").unwrap() > parse_version("1.100.100").unwrap());
    assert_eq!(parse_version("v1.2.3"), parse_version("1.2.3"));
    for invalid in [
        "1.2",
        "1.2.3.4",
        "1.02.3",
        "1.2.3-beta",
        "1.+2.3",
        "../1.2.3",
    ] {
        assert!(parse_version(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn parses_release_metadata_and_ignores_ineligible_releases() {
    let mut sample = sample_release();
    let release = parse_sample(&sample, "1.1.0").unwrap().unwrap();
    assert_eq!(release.version, "1.2.3");
    assert_eq!(release.notes, "Release notes");
    assert_eq!(release.light_url, None);
    assert!(release.page_url.ends_with("/releases/tag/v1.2.3"));
    assert_eq!(parse_sample(&sample, "v1.2.3").unwrap(), None);
    assert_eq!(parse_sample(&sample, "1.2.4").unwrap(), None);
    sample["draft"] = json!(true);
    assert_eq!(parse_sample(&sample, "1.1.0").unwrap(), None);
    sample["draft"] = json!(false);
    sample["prerelease"] = json!(true);
    sample["tag_name"] = json!("v1.2.3-beta.1");
    assert_eq!(parse_sample(&sample, "1.1.0").unwrap(), None);
    assert!(parse_latest(b"bad JSON", [0, 0, 0]).is_err());
}

#[test]
fn selects_only_matching_assets_and_allows_missing_checksum() {
    let mut sample = sample_release();
    let release = parse_sample(&sample, "0.0.0").unwrap().unwrap();
    assert_eq!(
        release.installer_url,
        format!("{BASE_URL}Glance-Setup-1.2.3.exe")
    );
    assert_eq!(
        release.sha256_url,
        Some(format!("{BASE_URL}Glance-Setup-1.2.3.exe.sha256"))
    );
    sample["assets"].as_array_mut().unwrap().remove(2);
    assert_eq!(
        parse_sample(&sample, "0.0.0").unwrap().unwrap().sha256_url,
        None
    );
    sample["assets"].as_array_mut().unwrap().pop();
    assert!(parse_sample(&sample, "0.0.0")
        .unwrap_err()
        .contains("no Glance-Setup-1.2.3.exe"));
}

#[test]
fn verifies_streamed_sha256_and_rejects_a_mismatch() {
    let name = "Glance-Setup-1.2.3.exe";
    let hex = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
    let expected = parse_checksum(format!("{hex} *{name}\r\n").as_bytes(), name).unwrap();
    assert_eq!(parse_checksum(hex.as_bytes(), name).unwrap(), expected);
    assert!(parse_checksum(format!("{hex} other.exe").as_bytes(), name).is_err());
    assert!(parse_checksum(b"bad checksum", name).is_err());

    let mut hash = Sha256::new().unwrap();
    hash.update(b"a").unwrap();
    hash.update(b"bc").unwrap();
    verify_checksum(hash, expected).unwrap();

    let mut hash = Sha256::new().unwrap();
    hash.update(b"abd").unwrap();
    assert_eq!(
        verify_checksum(hash, expected).unwrap_err(),
        "Installer SHA-256 mismatch"
    );
}

#[test]
fn selects_light_manifest_from_the_release_repository() {
    let mut sample = sample_release();
    let url = format!("{BASE_URL}Glance-Update.json");
    sample["assets"].as_array_mut().unwrap().push(json!({
        "name": "Glance-Update.json", "browser_download_url": url
    }));
    assert_eq!(parse_sample(&sample, "0.0.0").unwrap().unwrap().light_url, Some(url));
    sample["assets"][4]["browser_download_url"] = json!("https://example.org/Glance-Update.json");
    assert_eq!(parse_sample(&sample, "0.0.0").unwrap().unwrap().light_url, None);
}

fn sample_manifest() -> serde_json::Value {
    let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    json!({
        "version": "1.2.3",
        "base": "a".repeat(64),
        "pack": "glance.exe.lzms",
        "pack_sha256": digest,
        "exe_sha256": digest,
        "exe_size": 3,
    })
}

#[test]
fn validates_light_manifest_and_checksums() {
    let mut sample = sample_manifest();
    let parse = |value: &serde_json::Value| parse_manifest(value.to_string().as_bytes(), "1.2.3");
    let manifest = parse(&sample).unwrap();
    assert_eq!(manifest.pack, "glance.exe.lzms");
    assert_eq!(manifest.exe_size, 3);
    verify(b"abc", &manifest.pack_sha256, "Light update pack").unwrap();
    assert!(verify(b"abd", &manifest.pack_sha256, "Light update pack").is_err());
    assert!(verify(b"abd", &manifest.exe_sha256, "Light update executable").is_err());
    assert!(parse_manifest(sample.to_string().as_bytes(), "1.2.4").is_err());

    for name in ["", ".", "..", "../glance.exe", r"dir\file", "x?y", "x%2fy", "c:x"] {
        sample["pack"] = json!(name);
        assert!(parse(&sample).unwrap_err().contains("pack name"), "{name:?}");
    }
    sample = sample_manifest();
    sample["pack_sha256"] = json!("invalid");
    assert!(parse(&sample).is_err());
    sample = sample_manifest();
    sample["exe_size"] = json!(64 * 1024 * 1024 + 1);
    assert!(parse(&sample).is_err());
}

#[test]
fn base_id_is_sorted_and_ignores_download_caches() {
    let dir = std::env::temp_dir().join(format!("glance-base-id-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let dir = TempDir(dir);
    let redist = dir.0.join("redist");
    let iss = dir.0.join("setup-source.iss");
    fs::create_dir_all(redist.join("PawnIO")).unwrap();
    fs::write(redist.join("PawnIO/Z.BIN"), b"driver").unwrap();
    fs::create_dir_all(redist.join("OCR")).unwrap();
    fs::write(redist.join("OCR/A.DLL"), b"ocr").unwrap();
    fs::write(&iss, b"setup").unwrap();
    let id = base_id(&redist, &iss).unwrap();
    assert_eq!(id, "0af9561add6005978f6b4f31490ce3e6d6c4e2576d756253c7c21475d2b29626");

    fs::create_dir_all(redist.join(".download")).unwrap();
    fs::create_dir_all(redist.join("OCR/.download")).unwrap();
    fs::write(redist.join(".download/cached.zip"), b"cached").unwrap();
    fs::write(redist.join("OCR/.download/cached.zip"), b"cached").unwrap();
    assert_eq!(base_id(&redist, &iss).unwrap(), id);
    fs::write(redist.join("OCR/A.DLL"), b"new OCR").unwrap();
    assert_ne!(base_id(&redist, &iss).unwrap(), id);
}

#[test]
fn lzms_round_trip_requires_the_expected_size() {
    let exe = b"sample executable bytes\0".repeat(8192);
    let pack = compress(&exe).unwrap();
    assert!(pack.len() < exe.len());
    assert_eq!(decompress(&pack, exe.len()).unwrap(), exe);
    assert!(decompress(&pack, exe.len() - 1).is_err());
    assert!(decompress(&pack, exe.len() + 1).is_err());
}
