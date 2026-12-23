//! Finds a newer version on GitHub, downloads its installer, makes sure it is
//! the published file and starts it.
//!
//! What is downloaded here gets run, so nothing is taken on trust: addresses
//! must be GitHub's, and no file is started without a matching SHA-256.

use crate::config::AppConfig;
use crate::{log, win_ffi};
use serde_json::Value;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use windows::core::{w, PCWSTR};
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// The version of this program.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The project's page.
pub const HOME_PAGE_URL: &str = "https://github.com/reqonn/Rewarp";
/// The page with all versions, for downloading by hand.
pub const RELEASES_PAGE_URL: &str = "https://github.com/reqonn/Rewarp/releases";

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/reqonn/Rewarp/releases/latest";
const TRUSTED_HOSTS: [&str; 4] = [
    "github.com",
    "api.github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
/// What holds for every request. `--disable` must come first: it ignores the
/// user's own curl settings, which could change any of the others.
const CURL_RULES: &str = "--disable --proto =https --proto-redir =https --location --fail \
    --silent --show-error --globoff --user-agent Rewarp-Updater";
const INSTALLER_NAME: &str = "Rewarp-Setup-x64.exe";
/// How the names of all downloaded installers begin.
const DOWNLOAD_PREFIX: &str = "Rewarp-Setup-";
/// Anything smaller is an error page or a broken download.
const MIN_INSTALLER_BYTES: usize = 100_000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Others may read an open file, but not write, rename or delete it.
const FILE_SHARE_READ: u32 = 1;

const NO_INSTALLER: &str = "No installer .exe found on release";

/// A published version and where to get it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    /// The tag without its leading `v`.
    pub version: String,
    /// Its page on GitHub.
    pub page: String,
    pub installer: Option<Installer>,
    pub notes: String,
}

/// The installer of a release, and what its file is checked against.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Installer {
    pub url: String,
    /// 64 small hexadecimal digits.
    pub sha256: Option<String>,
    /// The address of a list of checksums, for when the release names none.
    pub checksums: Option<String>,
}

/// Whether `remote_tag` is a later version than `current`. False if either
/// can't be read, so that a strange tag never offers an update.
pub fn is_newer_version(remote_tag: &str, current: &str) -> bool {
    match (Version::parse(remote_tag), Version::parse(current)) {
        (Some(remote), Some(current)) => remote > current,
        _ => false,
    }
}

/// Asks GitHub for the latest release; `None` if this version is up to date.
/// Blocks for up to 8 seconds.
pub fn check_latest_release() -> Result<Option<ReleaseInfo>, String> {
    let accept = ["--header", "Accept: application/vnd.github+json"];
    let json = fetch(LATEST_RELEASE_API, 8, 0, &accept, None)
        .map_err(|_| "Unable to reach GitHub Releases")?;
    let release = parse_release(&json)?;
    Ok(release.filter(|release| is_newer_version(&release.tag, CURRENT_VERSION)))
}

/// Deletes installers of earlier updates. One that still runs can't be deleted
/// and stays until the next time.
pub fn remove_old_downloads() {
    remove_downloads_in(&updates_dir());
}

/// An installer that was downloaded and checked. The file is held open until it
/// is started, so nobody can change it in between.
#[derive(Debug)]
pub struct CheckedInstaller {
    path: PathBuf,
    file: File,
}

/// The open file cannot be compared, and the path says enough.
impl PartialEq for CheckedInstaller {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}

impl CheckedInstaller {
    /// Starts it. It then closes and reopens Rewarp by itself, so nothing may
    /// be under way that would be lost.
    pub fn start(self) -> Result<(), String> {
        let Self { path, file } = self;
        let started = launch(&path, file);
        if let Err(why) = &started {
            log::warn("updater", why);
            let _ = fs::remove_file(&path);
        }
        started
    }
}

/// Downloads the installer of `info` and checks it. Blocks until that is done.
pub fn download_installer(info: &ReleaseInfo) -> Result<CheckedInstaller, String> {
    if info.installer.is_none() {
        open_url(page_or_default(Some(&info.page)));
        return Err(format!("{NO_INSTALLER}; opened Releases page."));
    }
    let result = install(info, &updates_dir());
    if let Err(why) = &result {
        log::warn("updater", why);
    }
    result
}

/// Opens a web page in the default browser; anything but a plain `https`
/// address is ignored, since Windows would also start programs this way.
pub fn open_url(url: &str) {
    let url = url.trim();
    if !is_plain_https(url) {
        return;
    }
    // A quote is not valid in an address and could end the argument in the
    // browser's command line. Encoded it means the same.
    let wide = win_ffi::to_wide_null(&url.replace('"', "%22"));
    // SAFETY: `wide` ends with a zero and outlives the call; the other
    // pointers are constants or null, which the function allows.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Orders like the versions do: a preview is older than the finished version.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    numbers: [u64; 3],
    is_finished: bool,
}

impl Version {
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches(['v', 'V']);
        let text = text.split('+').next()?;
        let (number, is_finished) = match text.split_once('-') {
            Some((number, _preview)) => (number, false),
            None => (text, true),
        };
        let parts: Vec<&str> = number.split('.').collect();
        let values = parts
            .iter()
            .map(|part| whole_number(part))
            .collect::<Option<Vec<u64>>>()?;
        let numbers = match (parts.as_slice(), values.as_slice()) {
            // Tags once were written like 1.04 for what is 1.0.4.
            ([_, second], [major, last]) if second.len() > 1 && second.starts_with('0') => {
                [*major, 0, *last]
            }
            _ => std::array::from_fn(|i| values.get(i).copied().unwrap_or(0)),
        };
        Some(Self {
            numbers,
            is_finished,
        })
    }
}

/// Stricter than `parse` alone, which also takes a sign.
fn whole_number(text: &str) -> Option<u64> {
    text.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse().ok())?
}

fn is_plain_https(url: &str) -> bool {
    url.strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty())
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Whether an address is one of GitHub's own.
fn is_trusted(url: &str) -> bool {
    if !is_plain_https(url) {
        return false;
    }
    let rest = url.strip_prefix("https://").unwrap_or_default();
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // An `@` (`https://github.com@evil.example`) needs no check of its own:
    // with one, neither the name nor the port can fit.
    let name = match host.split_once(':') {
        Some((_, port)) if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) => {
            return false
        }
        Some((name, _)) => name,
        None => host,
    };
    TRUSTED_HOSTS
        .iter()
        .any(|trusted| trusted.eq_ignore_ascii_case(name))
}

fn page_or_default(url: Option<&str>) -> &str {
    url.filter(|url| is_trusted(url))
        .unwrap_or(RELEASES_PAGE_URL)
}

/// Makes one HTTPS request with the `curl.exe` that comes with Windows and
/// returns what it printed, or its error message. The time limit is for each
/// try; `folder` is where curl runs, for options that name a file.
///
/// Redirects are not held to the trusted hosts, as GitHub moves its downloads
/// now and then; the checksum decides about the installer.
fn fetch(
    url: &str,
    seconds: u32,
    retries: u32,
    options: &[&str],
    folder: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let mut command = Command::new(win_ffi::system_exe("curl.exe"));
    command.args(CURL_RULES.split_whitespace());
    command.args(["--max-time", &seconds.to_string()]);
    if retries > 0 {
        command.args(["--retry", &retries.to_string(), "--retry-delay", "2"]);
    }
    // After `--url` the address is a value, even if it began with a dash.
    command.args(options).args(["--url", url]);
    if let Some(folder) = folder {
        command.current_dir(folder);
    }
    command.stdin(Stdio::null());
    command.creation_flags(CREATE_NO_WINDOW);
    let output = command.output().map_err(|why| why.to_string())?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

/// Reads GitHub's answer; `None` if it doesn't describe a release.
fn parse_release(json: &[u8]) -> Result<Option<ReleaseInfo>, String> {
    let release: Value =
        serde_json::from_slice(json).map_err(|why| format!("Invalid release JSON: {why}"))?;
    let Some(tag) = release["tag_name"].as_str() else {
        return Ok(None);
    };
    let assets = trusted_assets(&release["assets"]);
    let installer = find_installer(&assets).map(|asset| Installer {
        url: asset.url.to_owned(),
        sha256: asset.digest.and_then(sha256_from_digest),
        checksums: find_checksum_list(&assets, asset.name),
    });
    Ok(Some(ReleaseInfo {
        tag: tag.to_owned(),
        version: tag.trim_start_matches(['v', 'V']).to_owned(),
        page: page_or_default(release["html_url"].as_str()).to_owned(),
        installer,
        notes: release["body"].as_str().unwrap_or_default().to_owned(),
    }))
}

/// A file of a release.
struct Asset<'a> {
    name: &'a str,
    url: &'a str,
    digest: Option<&'a str>,
}

fn trusted_assets(list: &Value) -> Vec<Asset<'_>> {
    let assets = list.as_array().into_iter().flatten().filter_map(|asset| {
        Some(Asset {
            name: asset["name"].as_str()?,
            url: asset["browser_download_url"].as_str()?,
            digest: asset["digest"].as_str(),
        })
    });
    assets.filter(|asset| is_trusted(asset.url)).collect()
}

fn find_named<'a, 'b>(assets: &'b [Asset<'a>], name: &str) -> Option<&'b Asset<'a>> {
    assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case(name))
}

fn find_installer<'a, 'b>(assets: &'b [Asset<'a>]) -> Option<&'b Asset<'a>> {
    let is_exe = |asset: &&Asset| asset.name.to_ascii_lowercase().ends_with(".exe");
    find_named(assets, INSTALLER_NAME).or_else(|| assets.iter().rfind(is_exe))
}

fn find_checksum_list(assets: &[Asset], installer: &str) -> Option<String> {
    let own = format!("{installer}.sha256");
    [own.as_str(), "checksums.txt", "sha256sums.txt"]
        .iter()
        .find_map(|name| find_named(assets, name))
        .map(|asset| asset.url.to_owned())
}

/// A checksum of 64 hexadecimal digits, in small letters.
fn sha256_text(text: &str) -> Option<String> {
    let is_valid = text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
    is_valid.then(|| text.to_ascii_lowercase())
}

/// GitHub writes `sha256:<checksum>`.
fn sha256_from_digest(digest: &str) -> Option<String> {
    let digest = digest.trim();
    match digest.split_once(':') {
        Some((kind, checksum)) if kind.eq_ignore_ascii_case("sha256") => sha256_text(checksum),
        Some(_) => None,
        None => sha256_text(digest),
    }
}

/// The checksum of `file` in a list with lines like `<checksum> *<name>`. A
/// line without a name counts for any file.
fn checksum_in_list(list: &str, file: &str) -> Option<String> {
    // Some editors and PowerShell begin a text file with this mark.
    list.trim_start_matches('\u{feff}')
        .lines()
        .find_map(|line| {
            let line = line.trim();
            let (checksum, name) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let checksum = sha256_text(checksum)?;
            let name = name.trim_start();
            let is_match = name.is_empty()
                || name
                    .strip_prefix('*')
                    .unwrap_or(name)
                    .eq_ignore_ascii_case(file);
            is_match.then_some(checksum)
        })
}

/// The last part of an address's path.
fn file_name_in(url: &str) -> &str {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    path.rsplit('/').next().unwrap_or_default()
}

fn updates_dir() -> PathBuf {
    AppConfig::app_data_dir().join("updates")
}

fn remove_downloads_in(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let is_download = entry
            .file_name()
            .to_string_lossy()
            .starts_with(DOWNLOAD_PREFIX);
        if is_download && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The version comes from the network: only harmless characters may get into
/// a file name, above all no folder separators.
fn download_name(version: &str) -> String {
    let is_safe = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    let version: String = version
        .chars()
        .map(|c| if is_safe(c) { c } else { '_' })
        .collect();
    format!("{DOWNLOAD_PREFIX}{version}-{}.exe", std::process::id())
}

/// Downloads into `folder` and checks; on any error the file goes.
fn install(info: &ReleaseInfo, folder: &Path) -> Result<CheckedInstaller, String> {
    let installer = info.installer.as_ref().ok_or(NO_INSTALLER)?;
    let url = &installer.url;
    if !is_trusted(url) {
        return Err("Untrusted installer download URL".to_owned());
    }
    let name = download_name(&info.version);
    let path = folder.join(&name);
    let result = download(url, folder, &name)
        .and_then(|()| open_checked(&path, installer, fetch_checksum_list));
    match result {
        Ok(file) => Ok(CheckedInstaller { path, file }),
        Err(why) => {
            let _ = fs::remove_file(&path);
            Err(why)
        }
    }
}

/// A slow connection may take as long as it needs, up to an hour. One that
/// brings less than a kilobyte a second for a minute has stalled.
const DOWNLOAD_SECS: u32 = 3600;
const GIVE_UP_STALLED: [&str; 4] = ["--speed-limit", "1000", "--speed-time", "60"];

fn download(url: &str, folder: &Path, name: &str) -> Result<(), String> {
    let failed = |why: String| {
        format!("Installer download failed. {why}")
            .trim_end()
            .to_owned()
    };
    fs::create_dir_all(folder).map_err(|why| failed(why.to_string()))?;
    // Removed rather than overwritten, in case it is a link to elsewhere.
    let _ = fs::remove_file(folder.join(name));
    // curl runs in the folder and gets the bare name, because it may not
    // understand a path with letters outside the system's code page.
    let [limit, bytes, time, secs] = GIVE_UP_STALLED;
    let options = [limit, bytes, time, secs, "--output", name];
    fetch(url, DOWNLOAD_SECS, 3, &options, Some(folder))
        .map(drop)
        .map_err(failed)
}

/// Fetches a file that has to have this fingerprint. It gets its name only
/// then.
pub fn download_checked(url: &str, to: &Path, sha: &str) -> Result<(), String> {
    let folder = to.parent().ok_or("no folder")?;
    fs::create_dir_all(folder).map_err(|why| why.to_string())?;
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let part = format!("{name}.{}.part", std::process::id());
    let unfinished = folder.join(&part);
    let checked = fetch(url, 900, 3, &["--output", &part], Some(folder)).and_then(|_| {
        let data = fs::read(&unfinished).map_err(|why| why.to_string())?;
        let same = sha256(&data)? == sha;
        if same { Ok(()) } else { Err(format!("{name} is not the file it should be")) }
    });
    let done = checked.and_then(|()| fs::rename(&unfinished, to).map_err(|why| why.to_string()));
    if done.is_err() {
        let _ = fs::remove_file(&unfinished);
    }
    done
}

fn fetch_checksum_list(url: &str) -> Option<String> {
    if !is_trusted(url) {
        return None;
    }
    let list = fetch(url, 15, 3, &[], None).ok()?;
    Some(String::from_utf8_lossy(&list).into_owned())
}

/// Checks the file at `path` and returns it still open. As long as the handle
/// lives nobody can change or replace the file, so what was checked is what
/// gets started. `fetch_list` gets the checksum list from its address.
fn open_checked(
    path: &Path,
    installer: &Installer,
    fetch_list: impl FnOnce(&str) -> Option<String>,
) -> Result<File, String> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|why| format!("Downloaded file missing: {why}"))?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)
        .map_err(|why| format!("Downloaded file unreadable: {why}"))?;
    if data.len() < MIN_INSTALLER_BYTES {
        return Err("Downloaded installer is incomplete".to_owned());
    }
    if !data.starts_with(b"MZ") {
        return Err("Downloaded file is not a valid Windows executable".to_owned());
    }
    let expected = expected_sha256(installer, fetch_list)?;
    if sha256(&data)? != expected {
        let why = "Installer SHA-256 verification failed (corrupted or tampered download)";
        return Err(why.to_owned());
    }
    Ok(file)
}

fn expected_sha256(
    installer: &Installer,
    fetch_list: impl FnOnce(&str) -> Option<String>,
) -> Result<String, String> {
    if let Some(checksum) = installer.sha256.as_deref().and_then(sha256_text) {
        return Ok(checksum);
    }
    let list_url = installer
        .checksums
        .as_deref()
        .ok_or("Release has no SHA-256 checksum; download it from the Releases page.")?;
    let list = fetch_list(list_url).ok_or("Failed to download release checksum file")?;
    checksum_in_list(&list, file_name_in(&installer.url))
        .ok_or_else(|| "No matching SHA-256 entry in release checksum file".to_owned())
}

/// SHA-256 in small hexadecimal digits, computed by Windows.
fn sha256(data: &[u8]) -> Result<String, String> {
    // The binding panics for lengths that don't fit into 32 bits.
    if u32::try_from(data.len()).is_err() {
        return Err("SHA-256: file too large".to_owned());
    }
    let mut hash = [0u8; 32];
    // SAFETY: the algorithm handle is a constant of Windows 10 and later that
    // needs no opening or closing; both slices are valid for the whole call,
    // and `hash` has exactly the length of a SHA-256.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) };
    status.ok().map_err(|why| format!("SHA-256: {why}"))?;
    Ok(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Starts the checked installer for the folder this program runs from.
/// `checked` is only let go once Windows has loaded the file.
fn launch(path: &Path, checked: File) -> Result<(), String> {
    let failed = |why: std::io::Error| format!("Failed to launch installer: {why}");
    let program = std::env::current_exe().map_err(failed)?;
    let folder = program.parent().unwrap_or(Path::new(""));
    Command::new(path)
        .args([OsStr::new("--dir"), folder.as_os_str()])
        .spawn()
        .map_err(failed)?;
    drop(checked);
    Ok(())
}

#[cfg(test)]
mod tests;
