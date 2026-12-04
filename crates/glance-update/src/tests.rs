use super::*;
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
