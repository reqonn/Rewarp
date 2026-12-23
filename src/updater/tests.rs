//! Without network and without starting anything.

use super::*;
use serde_json::json;

const GOOD_URL: &str = "https://github.com/reqonn/Rewarp/releases/download/v3/Rewarp-Setup-x64.exe";

struct TempFolder(PathBuf);

impl TempFolder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rewarp-update-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn parsed(release: Value) -> ReleaseInfo {
    parse_release(release.to_string().as_bytes())
        .unwrap()
        .unwrap()
}

fn asset(name: &str, host: &str) -> Value {
    json!({ "name": name, "browser_download_url": format!("https://{host}/{name}") })
}

#[test]
fn versions_are_compared() {
    for (remote, current, newer) in [
        ("v2.10.0", "2.9.1", true),
        ("v2.0.0", "2.0.0-beta", true),
        ("v2.0.0", "2.0.0", false),
        ("v2.0.0-beta2", "2.0.0-beta1", false),
        ("v1.1.0", "1.04", true),
        ("v1.04", "1.1.0", false),
        ("v1.04", "1.0.3", true),
        (" vV3 ", "2.9.9.9", true),
        ("2.0.0.7", "2.0.0+build-1", false),
        ("nonsense", "2.0.0", false),
        ("3.0.0", "", false),
        ("3..1", "2.0.0", false),
        ("3.0.0.x", "2.0.0", false),
        ("99999999999999999999999", "2.0.0", false),
    ] {
        assert_eq!(
            is_newer_version(remote, current),
            newer,
            "{remote} / {current}"
        );
    }
}

#[test]
fn only_githubs_addresses_are_trusted() {
    for url in [
        GOOD_URL,
        "https://API.github.com:443/x",
        "https://github.com?x@y",
        RELEASES_PAGE_URL,
    ] {
        assert!(is_trusted(url), "{url}");
    }
    for url in [
        "http://github.com/x",
        "HTTPS://github.com/x",
        "https://",
        "https://https://github.com/x",
        "https://github.com.evil.example/x",
        "https://evil.example/github.com",
        "https://github.com@evil.example/x",
        "https://github.com:443@evil.example/x",
        "https://user@github.com/x",
        "https://github.com:/x",
        "https://github.com:4a/x",
        "https://github.com\\@evil.example/x",
        "https://github.com/a b",
        "https://github.com/a\u{7f}",
        " https://github.com/x",
        "--output",
    ] {
        assert!(!is_trusted(url), "{url}");
    }
}

#[test]
fn a_release_is_read() {
    let mut setup = asset("Rewarp-Setup-x64.exe", "github.com");
    setup["digest"] = format!("SHA256:{}", "AB".repeat(32)).into();
    let release = parsed(json!({ "tag_name": "v3.0.0", "assets": [
        asset("checksums.txt", "github.com"),
        setup,
        asset("Rewarp-Setup-x64.exe.sha256", "github.com"),
        asset("Rewarp-Portable.exe", "github.com"),
    ]}));
    assert_eq!(
        (release.tag.as_str(), release.version.as_str()),
        ("v3.0.0", "3.0.0")
    );
    assert_eq!(release.page, RELEASES_PAGE_URL);
    let installer = Installer {
        url: "https://github.com/Rewarp-Setup-x64.exe".to_owned(),
        sha256: Some("ab".repeat(32)),
        checksums: Some("https://github.com/Rewarp-Setup-x64.exe.sha256".to_owned()),
    };
    assert_eq!(release.installer, Some(installer));
}

#[test]
fn strange_releases_do_no_harm() {
    let release = parsed(
        json!({ "tag_name": "v3", "html_url": "https://evil.example/", "assets": [
            asset("Rewarp-Setup-x64.exe", "github.com.evil.example"), 5, {},
        ]}),
    );
    assert_eq!(release.page, RELEASES_PAGE_URL);
    assert_eq!(release.installer, None);
    let assets = json!([asset("a.exe", "github.com"), asset("b.EXE", "github.com")]);
    let release = parsed(json!({ "tag_name": "v3", "assets": assets }));
    assert_eq!(
        release.installer.map(|installer| installer.url).as_deref(),
        Some("https://github.com/b.EXE")
    );
    assert_eq!(parse_release(b"{}"), Ok(None));
    assert_eq!(parse_release(b"[1]"), Ok(None));
    assert!(parse_release(b"<html>")
        .unwrap_err()
        .starts_with("Invalid release JSON: "));
}

#[test]
fn checksum_lists_are_read() {
    let (a, b) = ("a".repeat(64), "b".repeat(64));
    let list = format!(
        "# sums\n\n{a}  other.exe\r\n{} *Rewarp-Setup-x64.exe\r\n",
        b.to_uppercase()
    );
    assert_eq!(checksum_in_list(&list, "rewarp-setup-x64.exe"), Some(b));
    assert_eq!(checksum_in_list(&list, "missing.exe"), None);
    assert_eq!(
        checksum_in_list(&format!("\u{feff}{a}\n"), "x.exe"),
        Some(a.clone())
    );
    assert_eq!(checksum_in_list(&format!("{a}0  x.exe"), "x.exe"), None);
    assert_eq!(file_name_in("https://github.com/a/b.exe?c=/d#e"), "b.exe");
    assert_eq!(sha256_from_digest(&format!("md5:{a}")), None);
}

#[test]
fn a_download_is_checked() {
    let dir = TempFolder::new("check");
    let path = dir.0.join("x.exe");
    let check = |info: &Installer, list: Option<String>| {
        open_checked(&path, info, |_| list)
            .map(drop)
            .unwrap_err()
    };
    let mut info = Installer { url: GOOD_URL.to_owned(), ..Installer::default() };
    assert!(check(&info, None).starts_with("Downloaded file missing: "));
    fs::write(&path, "MZ").unwrap();
    assert_eq!(check(&info, None), "Downloaded installer is incomplete");
    fs::write(&path, vec![0; MIN_INSTALLER_BYTES]).unwrap();
    assert_eq!(
        check(&info, None),
        "Downloaded file is not a valid Windows executable"
    );
    let mut data = b"MZ".to_vec();
    data.resize(MIN_INSTALLER_BYTES, 7);
    fs::write(&path, &data).unwrap();
    assert!(check(&info, None).starts_with("Release has no SHA-256 checksum"));
    info.checksums = Some("https://github.com/sums".to_owned());
    assert_eq!(
        check(&info, None),
        "Failed to download release checksum file"
    );
    let other = format!("{} other.exe", "a".repeat(64));
    assert!(check(&info, Some(other)).starts_with("No matching SHA-256 entry"));
    let wrong = format!("{} Rewarp-Setup-x64.exe", "a".repeat(64));
    assert!(check(&info, Some(wrong)).starts_with("Installer SHA-256 verification failed"));

    info.sha256 = Some(sha256(&data).unwrap());
    let open = open_checked(&path, &info, |_| panic!("not needed")).unwrap();
    assert!(fs::write(&path, "swapped").is_err());
    assert!(fs::remove_file(&path).is_err());
    assert!(fs::rename(&path, dir.0.join("y.exe")).is_err());
    assert_eq!(fs::read(&path).unwrap(), data);
    drop(open);
}

#[test]
fn an_untrusted_installer_is_not_even_fetched() {
    let dir = TempFolder::new("untrusted");
    let updates = dir.0.join("updates");
    let mut info = ReleaseInfo::default();
    assert_eq!(install(&info, &updates), Err(NO_INSTALLER.to_owned()));
    let url = "https://github.com.evil.example/x.exe".to_owned();
    info.installer = Some(Installer { url, ..Installer::default() });
    assert_eq!(
        install(&info, &updates),
        Err("Untrusted installer download URL".to_owned())
    );
    assert!(!updates.exists());
}

#[test]
fn windows_computes_the_hash() {
    let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(sha256(b"abc").as_deref(), Ok(abc));
}

#[test]
fn only_downloaded_installers_are_removed() {
    let dir = TempFolder::new("remove");
    let name = download_name("3.0/..\\é");
    assert_eq!(
        name,
        format!("Rewarp-Setup-3.0_..__-{}.exe", std::process::id())
    );
    fs::write(dir.0.join(&name), "").unwrap();
    fs::write(dir.0.join("notes.txt"), "").unwrap();
    fs::create_dir(dir.0.join("Rewarp-Setup-folder")).unwrap();
    remove_downloads_in(&dir.0);
    remove_downloads_in(&dir.0.join("missing"));
    assert!(!dir.0.join(&name).exists());
    assert!(dir.0.join("notes.txt").exists() && dir.0.join("Rewarp-Setup-folder").exists());
}

#[test]
fn admin_rights_are_only_asked_for_where_they_are_needed() {
    let dir = TempFolder::new("rights");
    assert!(!needs_admin(&dir.0));
    assert!(!needs_admin(&dir.0.join("missing")), "another problem");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0, "nothing stays there");
    let programs = std::env::var_os("ProgramFiles").unwrap();
    assert_eq!(needs_admin(Path::new(&programs)), !win_ffi::is_elevated());
}
