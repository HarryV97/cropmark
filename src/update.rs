//! Update checking: the manifest format and the "is this newer?" decision.
//!
//! The app only ever *tells* the user about a newer build and opens the download page. It does
//! not download or replace itself.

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
    pub notes: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum UpdateStatus {
    #[default]
    Unknown,
    Checking,
    UpToDate,
    Available(UpdateInfo),
    Failed(String),
}

pub fn parse_manifest(json: &str) -> Result<UpdateInfo, String> {
    let mut info: UpdateInfo = serde_json::from_str(json).map_err(|_| "no update information was found at the update address".to_string())?;
    if version_parts(&info.version).is_empty() {
        return Err("the update information has no version".into());
    }
    // The page is handed to the shell to open, so refuse anything that is not a plain web address.
    if !info.page.starts_with("https://") || info.page.chars().any(|c| c.is_whitespace() || c.is_control()) {
        info.page.clear();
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
        assert!(parse_manifest(r#"{"build":3}"#).is_err());
    }
}
