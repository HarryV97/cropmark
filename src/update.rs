//! Update checking: the manifest format and the "is this newer?" decision.
//!
//! Checking is automatic; installing never is. The app tells the user about a newer build and,
//! when they ask for it, downloads that build, checks it against the published checksum and
//! swaps it in.

use serde::Deserialize;
use std::cmp::Ordering;

/// What the published `version.json` contains.
#[derive(Clone, Debug, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct UpdateInfo {
    pub version: String,
    /// Increases with every published build, so rebuilds of the same version are still noticed.
    pub build: u64,
    /// Page to open for downloading. Only `https://` addresses are honoured.
    pub page: String,
    /// Direct address of the new executable. Empty means the project's standard location.
    pub exe: String,
    /// SHA-256 of that executable, in hexadecimal. Without it the app will not install the
    /// update itself, because it could not tell a complete download from a damaged one.
    pub sha256: String,
    pub notes: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum UpdateStatus {
    #[default]
    Unknown,
    Checking,
    UpToDate,
    Available(UpdateInfo),
    /// Downloading and installing the named version.
    Installing(String),
    Failed(String),
}

pub fn parse_manifest(json: &str) -> Result<UpdateInfo, String> {
    let mut info: UpdateInfo = serde_json::from_str(json).map_err(|_| "no update information was found at the update address".to_string())?;
    if version_parts(&info.version).is_empty() {
        return Err("the update information has no version".into());
    }
    // The page is handed to the shell to open, so refuse anything that is not a plain web address.
    let web_address = |s: &str| s.starts_with("https://") && !s.chars().any(|c| c.is_whitespace() || c.is_control());
    if !web_address(&info.page) {
        info.page.clear();
    }
    // The executable may also come from this machine, which is how the update path is tested.
    let local = info.exe.starts_with("http://127.0.0.1") || info.exe.starts_with("http://localhost");
    if !web_address(&info.exe) && !local {
        info.exe.clear();
    }
    info.sha256 = info.sha256.trim().to_ascii_lowercase();
    if info.sha256.len() != 64 || !info.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        info.sha256.clear();
    }
    info.notes.truncate(300);
    Ok(info)
}

/// `"0.2.1"` -> `[0, 2, 1]`. Anything after the numbers (`-beta`, `+meta`) is ignored.
fn version_parts(v: &str) -> Vec<u64> {
    v.trim()
        .trim_start_matches('v')
        .split('.')
        .map_while(|p| {
            let digits: String = p.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u64>().ok()
        })
        .collect()
}

fn compare_versions(a: &str, b: &str) -> Ordering {
    let (a, b) = (version_parts(a), version_parts(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x.cmp(&y);
        }
    }
    Ordering::Equal
}

/// Whether `info` describes something newer than the running program. A `current_build` of 0
/// means a local development build, which is only ever superseded by a higher version number.
pub fn is_newer(current_version: &str, current_build: u64, info: &UpdateInfo) -> bool {
    match compare_versions(&info.version, current_version) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => current_build != 0 && info.build > current_build,
    }
}

/// `0.2.0 (build 14)`, or just the version for a development build.
pub fn describe(version: &str, build: u64) -> String {
    if build == 0 {
        version.to_string()
    } else {
        format!("{version} (build {build})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(version: &str, build: u64) -> UpdateInfo {
        UpdateInfo { version: version.into(), build, ..Default::default() }
    }

    #[test]
    fn higher_versions_are_newer_and_lower_ones_are_not() {
        assert!(is_newer("0.2.0", 5, &info("0.3.0", 1)));
        assert!(is_newer("0.9.9", 5, &info("0.10.0", 1)), "compared as numbers, not text");
        assert!(is_newer("0.2", 5, &info("0.2.1", 1)));
        assert!(!is_newer("0.3.0", 5, &info("0.2.9", 99)));
        assert!(is_newer("0.2.0", 5, &info("v0.3.0-beta", 1)));
    }

    #[test]
    fn the_same_version_is_newer_only_with_a_higher_build() {
        assert!(is_newer("0.2.0", 5, &info("0.2.0", 6)));
        assert!(!is_newer("0.2.0", 5, &info("0.2.0", 5)));
        assert!(!is_newer("0.2.0", 5, &info("0.2.0", 4)));
        assert!(!is_newer("0.2.0", 0, &info("0.2.0", 6)), "development builds ignore build numbers");
    }

    #[test]
    fn manifests_are_parsed_and_untrusted_links_dropped() {
        let ok = parse_manifest(r#"{"version":"0.3.0","build":12,"page":"https://example.com/releases/latest","notes":"OCR"}"#).unwrap();
        assert_eq!((ok.version.as_str(), ok.build), ("0.3.0", 12));
        assert_eq!(ok.page, "https://example.com/releases/latest");

        for bad in ["file:///C:/Windows/System32/calc.exe", "C:\\evil.exe", "http://example.com", "https://a b"] {
            let m = parse_manifest(&format!(r#"{{"version":"1.0.0","page":{}}}"#, serde_json::to_string(bad).unwrap())).unwrap();
            assert_eq!(m.page, "", "{bad} must not be opened");
        }
        assert!(parse_manifest("<html>Not Found</html>").is_err());

        // The checksum is only kept if it is a real SHA-256, and the download address only if
        // it is a web address.
        let sum = "AB".repeat(32);
        let m = parse_manifest(&format!(r#"{{"version":"1.0.0","sha256":"{sum}","exe":"https://example.com/app.exe"}}"#)).unwrap();
        assert_eq!(m.sha256, "ab".repeat(32));
        assert_eq!(m.exe, "https://example.com/app.exe");
        let m = parse_manifest(r#"{"version":"1.0.0","sha256":"abc123","exe":"ftp://example.com/app.exe"}"#).unwrap();
        assert_eq!((m.sha256.as_str(), m.exe.as_str()), ("", ""));
        assert!(parse_manifest(r#"{"build":3}"#).is_err());
    }
}
