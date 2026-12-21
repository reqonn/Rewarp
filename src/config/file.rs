//! Reads and writes the settings file. They are saved twice, as TOML and as
//! a hidden JSON copy, so that a damaged file does not lose them.

use std::fs;
use std::io::ErrorKind;
use std::sync::Mutex;

use super::*;

/// What went wrong with the settings, until somebody has taken it to show it.
static WARNING: Mutex<Option<String>> = Mutex::new(None);

fn warning() -> std::sync::MutexGuard<'static, Option<String>> {
    WARNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads one of the two files. `Ok(None)` when there is none.
fn read(file: &Path, parse: impl Fn(&str) -> Result<AppConfig, String>) -> Result<Option<AppConfig>, String> {
    match fs::read_to_string(file) {
        Ok(text) => parse(&text).map(|cfg| Some(normalize_loaded_config(cfg))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

impl AppConfig {
    /// Where Rewarp keeps its settings and its list of clips.
    pub fn app_data_dir() -> PathBuf {
        let own = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
        if let Some(own) = own.filter(|dir| dir.join("portable.flag").exists()) {
            return own.join("data");
        }
        match std::env::var_os("APPDATA") {
            Some(appdata) => PathBuf::from(appdata).join("Rewarp"),
            None => PathBuf::from(".rewarp"),
        }
    }

    /// Whether the settings were lost and the defaults are in use. Until the
    /// warning is taken.
    pub fn last_load_failed() -> bool {
        warning().is_some()
    }

    pub fn take_last_load_warning() -> Option<String> {
        warning().take()
    }

    pub fn load_from_dir(dir: &Path) -> Self {
        // Older versions left the spare copy in sight.
        crate::win_ffi::hide_path(&dir.join("config.json"));
        let files = [
            read(&dir.join("config.toml"), |text| toml::from_str(text).map_err(|e| e.to_string())),
            read(&dir.join("config.json"), |text| serde_json::from_str(text).map_err(|e| e.to_string())),
        ];
        let mut damaged: Vec<(&str, String)> = Vec::new();
        for (name, file) in ["config.toml", "config.json"].into_iter().zip(files) {
            match file {
                Ok(Some(cfg)) => {
                    if let Some((other, why)) = damaged.first() {
                        crate::log::warn("config", &format!("{other} is damaged ({why}); settings taken from {name}"));
                    }
                    return cfg;
                }
                Ok(None) => {}
                Err(why) => damaged.push((name, why)),
            }
        }
        for (name, why) in damaged {
            let kept = dir.join(format!("{name}.bad.{}", crate::win_ffi::unix_now_secs()));
            let _ = fs::rename(dir.join(name), &kept);
            let text = format!("{name} failed to parse ({why}); backed up to {} and reset to defaults.", kept.display());
            crate::log::error("config", &text);
            warning().get_or_insert(text);
        }
        let cfg = Self::default();
        let _ = cfg.save_to_dir(dir);
        cfg
    }

    pub fn save_to_dir(&self, dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let _ = fs::create_dir_all(&self.clips_folder);
        let toml = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        write_atomic(&dir.join("config.toml"), toml.as_bytes())?;
        // The spare copy is hidden: people should only see one settings file.
        let spare = dir.join("config.json");
        write_atomic(&spare, &serde_json::to_vec_pretty(self)?)?;
        crate::win_ffi::hide_path(&spare);
        Ok(())
    }
}

/// Replaces a file in one step: whatever happens, it is the old one or the new
/// one, never half of it.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    static NO: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let no = NO.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!("{name}.tmp.{}.{no}", std::process::id()));
    fs::write(&tmp, data)?;
    let mut tries = 0;
    loop {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            // Somebody is reading it, such as a virus scanner.
            Err(_) if tries < 3 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_replaced_whole() {
        let dir = crate::test_dir::TestDir::new("atomic");
        let file = dir.join("a.txt");
        write_atomic(&file, b"one").unwrap();
        write_atomic(&file, b"two").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two");
        assert_eq!(fs::read_dir(&*dir).unwrap().count(), 1, "nothing left over");
        assert!(write_atomic(&dir.join("no/folder"), b"x").is_err());
    }
}
