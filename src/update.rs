//! Update checking: the manifest format and the "is this newer?" decision.
//!
//! Checking is automatic; installing never is. The app tells the user about a newer build and,
//! when they ask for it, downloads that build, checks it against the published checksum and
//! swaps it in.
//!
//! Installing never trusts what an earlier check found: by the time someone clicks "Install",
//! that information can be hours old and a newer build may have replaced it. [`fetch_update`]
//! therefore fetches the release information afresh, downloads the file it names, and checks the
//! two belong together before anything is touched.

use crate::sha256::sha256_hex;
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

/// Attempts at fetching information and file before giving up. A second attempt covers a build
/// published halfway through a download; a third covers a brief network hiccup on top.
pub const INSTALL_ATTEMPTS: u32 = 3;

/// The network as the updater sees it. The app implements it over HTTPS; tests use fakes.
pub trait Source {
    /// Fetch and parse the current release information.
    fn manifest(&self) -> Result<UpdateInfo, String>;
    /// Download a file in full.
    fn download(&self, url: &str) -> Result<Vec<u8>, String>;
    /// Wait a little before trying again.
    fn pause(&self, attempt: u32);
}

#[derive(Debug, PartialEq)]
pub enum Fetched {
    /// Nothing newer than the running version is published (any more).
    UpToDate,
    /// The program file of the newest build, checked against its published checksum.
    Ready(UpdateInfo, Vec<u8>),
}

/// Why an install did not happen. Each says what went wrong in words for the user; none of
/// them leaves anything changed.
#[derive(Debug, PartialEq, Clone)]
pub enum FetchError {
    /// The release information or the file could not be downloaded.
    Unreachable(String),
    /// The release information names no checksum, so a download could not be verified.
    NoChecksum,
    /// What came back was not a Windows program (an error or sign-in page, typically).
    NotAProgram,
    /// The file never matched the checksum published with it.
    Mismatch,
}

impl FetchError {
    pub fn message(&self) -> String {
        match self {
            FetchError::Unreachable(why) => format!("The update could not be downloaded ({why}). Check the internet connection and try again."),
            FetchError::NoChecksum => "This update cannot be installed from inside Cropmark. Download it from the release page instead.".into(),
            FetchError::NotAProgram => "The download was not the Cropmark program (the server may have sent an error page). Try again later.".into(),
            FetchError::Mismatch => "The downloaded file did not match the published version, so it was not installed. Try again later.".into(),
        }
    }
}

/// A Windows program starts with "MZ" and points, near the start, to a "PE" signature.
pub fn looks_like_program(bytes: &[u8]) -> bool {
    if bytes.len() < 512 || !bytes.starts_with(b"MZ") {
        return false;
    }
    let at = u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]) as usize;
    bytes.get(at..at + 4) == Some(b"PE\0\0".as_slice())
}

/// Find, download and verify the newest build. `default_exe` is used when the release
/// information does not name the file (releases published before it did).
pub fn fetch_update(src: &impl Source, current_version: &str, current_build: u64, default_exe: &str) -> Result<Fetched, FetchError> {
    let mut last = FetchError::Unreachable("no attempt was made".into());
    for attempt in 0..INSTALL_ATTEMPTS {
        if attempt > 0 {
            src.pause(attempt);
        }
        // Fresh every time: if a new build appeared mid-download, this is where we learn of it.
        let info = match src.manifest() {
            Ok(info) => info,
            Err(why) => {
                last = FetchError::Unreachable(why);
                continue;
            }
        };
        if !is_newer(current_version, current_build, &info) {
            return Ok(Fetched::UpToDate);
        }
        if info.sha256.is_empty() {
            return Err(FetchError::NoChecksum);
        }
        let url = if info.exe.is_empty() { default_exe.to_string() } else { info.exe.clone() };
        let bytes = match src.download(&url) {
            Ok(bytes) => bytes,
            Err(why) => {
                last = FetchError::Unreachable(why);
                continue;
            }
        };
        if !looks_like_program(&bytes) {
            last = FetchError::NotAProgram;
            continue;
        }
        if sha256_hex(&bytes) == info.sha256 {
            return Ok(Fetched::Ready(info, bytes));
        }
        last = FetchError::Mismatch;
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A smallest-possible "program": MZ header pointing at a PE signature, then some content.
    fn program(tag: u8) -> Vec<u8> {
        let mut b = vec![0u8; 1024];
        b[0] = b'M';
        b[1] = b'Z';
        b[0x3C..0x40].copy_from_slice(&128u32.to_le_bytes());
        b[128..132].copy_from_slice(b"PE\0\0");
        b[600] = tag;
        b
    }

    fn release(build: u64, file: &[u8]) -> UpdateInfo {
        UpdateInfo {
            version: "1.0.0".into(),
            build,
            exe: format!("https://example.com/build-{build}/app.exe"),
            sha256: sha256_hex(file),
            ..Default::default()
        }
    }

    /// Scripted network: release information and downloads are answered from queues, so each
    /// call can see a different state of the world. The last entry repeats once a queue runs out.
    struct Fake {
        manifests: RefCell<Vec<Result<UpdateInfo, String>>>,
        files: RefCell<Vec<(String, Result<Vec<u8>, String>)>>,
        downloads: RefCell<Vec<String>>,
        pauses: RefCell<u32>,
    }

    impl Fake {
        fn new(manifests: Vec<Result<UpdateInfo, String>>, files: Vec<(&str, Result<Vec<u8>, String>)>) -> Fake {
            Fake {
                manifests: RefCell::new(manifests),
                files: RefCell::new(files.into_iter().map(|(u, r)| (u.to_string(), r)).collect()),
                downloads: RefCell::new(Vec::new()),
                pauses: RefCell::new(0),
            }
        }
    }

    impl Source for Fake {
        fn manifest(&self) -> Result<UpdateInfo, String> {
            let mut m = self.manifests.borrow_mut();
            if m.len() > 1 { m.remove(0) } else { m[0].clone() }
        }
        fn download(&self, url: &str) -> Result<Vec<u8>, String> {
            self.downloads.borrow_mut().push(url.to_string());
            let mut f = self.files.borrow_mut();
            let i = f.iter().position(|(u, _)| u == url).ok_or_else(|| "404".to_string())?;
            // Answers for the same address are used up in order, except the last one.
            if f.iter().filter(|(u, _)| u == url).count() > 1 { f.remove(i).1 } else { f[i].1.clone() }
        }
        fn pause(&self, _attempt: u32) {
            *self.pauses.borrow_mut() += 1;
        }
    }

    #[test]
    fn a_published_build_is_downloaded_and_verified() {
        let file = program(7);
        let src = Fake::new(vec![Ok(release(7, &file))], vec![("https://example.com/build-7/app.exe", Ok(file.clone()))]);
        assert_eq!(fetch_update(&src, "1.0.0", 6, ""), Ok(Fetched::Ready(release(7, &file), file)));
    }

    #[test]
    fn information_from_an_earlier_check_is_never_relied_on() {
        // The situation that broke an update in the field: the app had seen build 5 announced,
        // build 6 replaced it, and only then was "Install" clicked. Fetching afresh finds 6.
        let six = program(6);
        let src = Fake::new(vec![Ok(release(6, &six))], vec![("https://example.com/build-6/app.exe", Ok(six.clone()))]);
        match fetch_update(&src, "1.0.0", 4, "") {
            Ok(Fetched::Ready(info, _)) => assert_eq!(info.build, 6),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_build_published_during_the_download_is_picked_up_on_the_next_attempt() {
        // Old-style releases share one address, so the file changes under the information.
        let (five, six) = (program(5), program(6));
        let shared = "https://example.com/latest/app.exe";
        let mut r5 = release(5, &five);
        r5.exe = shared.into();
        let mut r6 = release(6, &six);
        r6.exe = shared.into();
        let src = Fake::new(vec![Ok(r5), Ok(r6.clone())], vec![(shared, Ok(six.clone()))]);
        assert_eq!(fetch_update(&src, "1.0.0", 4, ""), Ok(Fetched::Ready(r6, six)));
        assert_eq!(*src.pauses.borrow(), 1);
    }

    #[test]
    fn a_file_that_never_matches_is_refused() {
        let file = program(7);
        let mut info = release(7, &file);
        info.sha256 = "0".repeat(64);
        let src = Fake::new(vec![Ok(info)], vec![("https://example.com/build-7/app.exe", Ok(file))]);
        assert_eq!(fetch_update(&src, "1.0.0", 6, ""), Err(FetchError::Mismatch));
        assert_eq!(src.downloads.borrow().len(), INSTALL_ATTEMPTS as usize, "it tried more than once");
    }

    #[test]
    fn an_error_page_is_recognised_as_not_the_program() {
        let file = program(7);
        let page = b"<!DOCTYPE html><html><body>Rate limit exceeded</body></html>".repeat(20);
        let src = Fake::new(vec![Ok(release(7, &file))], vec![("https://example.com/build-7/app.exe", Ok(page))]);
        assert_eq!(fetch_update(&src, "1.0.0", 6, ""), Err(FetchError::NotAProgram));
    }

    #[test]
    fn a_dropped_connection_is_retried() {
        let file = program(7);
        let url = "https://example.com/build-7/app.exe";
        let src = Fake::new(
            vec![Err("timed out".into()), Ok(release(7, &file))],
            vec![(url, Err("connection reset".into())), (url, Ok(file.clone()))],
        );
        assert!(matches!(fetch_update(&src, "1.0.0", 6, ""), Ok(Fetched::Ready(_, _))));
        assert_eq!(*src.pauses.borrow(), 2);
    }

    #[test]
    fn a_network_that_stays_down_is_reported_as_such() {
        let src = Fake::new(vec![Err("no internet".into())], vec![]);
        let err = fetch_update(&src, "1.0.0", 6, "").unwrap_err();
        assert_eq!(err, FetchError::Unreachable("no internet".into()));
        assert!(err.message().contains("Check the internet connection"));
    }

    #[test]
    fn nothing_is_downloaded_when_the_newest_build_is_already_running() {
        let src = Fake::new(vec![Ok(release(6, &program(6)))], vec![]);
        assert_eq!(fetch_update(&src, "1.0.0", 6, ""), Ok(Fetched::UpToDate));
        assert!(src.downloads.borrow().is_empty());
    }

    #[test]
    fn releases_without_a_file_address_use_the_default_one() {
        let file = program(7);
        let mut info = release(7, &file);
        info.exe.clear();
        let src = Fake::new(vec![Ok(info)], vec![("https://example.com/default.exe", Ok(file))]);
        assert!(matches!(fetch_update(&src, "1.0.0", 6, "https://example.com/default.exe"), Ok(Fetched::Ready(_, _))));
    }

    #[test]
    fn without_a_checksum_nothing_is_downloaded() {
        let mut info = release(7, &program(7));
        info.sha256.clear();
        let src = Fake::new(vec![Ok(info)], vec![]);
        assert_eq!(fetch_update(&src, "1.0.0", 6, ""), Err(FetchError::NoChecksum));
        assert!(src.downloads.borrow().is_empty());
    }

    #[test]
    fn only_real_programs_pass_the_program_check() {
        assert!(looks_like_program(&program(1)));
        assert!(!looks_like_program(b"MZ"));
        let mut broken = program(1);
        broken[0x3C..0x40].copy_from_slice(&5000u32.to_le_bytes());
        assert!(!looks_like_program(&broken), "a pointer past the end of the file");
    }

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
