//! The buttons that were chosen last. The bar opens with them again, also after
//! a restart.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rewarp::config::AppConfig;

use super::bar::Take;
use super::choice::Shape;

type Chosen = (Take, Shape);

static LAST: Mutex<Option<Chosen>> = Mutex::new(None);

fn file() -> PathBuf {
    AppConfig::app_data_dir().join("snip.json")
}

pub(super) fn chosen() -> Chosen {
    let known = LAST.lock().ok().and_then(|last| *last);
    known.or_else(|| read(&file())).unwrap_or((Take::Photo, Shape::Area))
}

pub(super) fn keep(chosen: Chosen) {
    if chosen.0 == Take::Text {
        rewarp::read_text::prepare();
    }
    let Ok(mut last) = LAST.lock() else { return };
    // Tests leave the user's file alone.
    if last.replace(chosen) != Some(chosen) && !cfg!(test) {
        write(&file(), chosen);
    }
}

fn read(file: &Path) -> Option<Chosen> {
    serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
}

fn write(file: &Path, chosen: Chosen) {
    if let Ok(text) = serde_json::to_string(&chosen) {
        let _ = std::fs::write(file, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_back_from_the_file() {
        let file = std::env::temp_dir().join(format!("rewarp_snip_{}.json", std::process::id()));
        assert_eq!(read(&file), None);
        write(&file, (Take::Video, Shape::Screen));
        assert_eq!(read(&file), Some((Take::Video, Shape::Screen)));
        std::fs::write(&file, "?").unwrap();
        assert_eq!(read(&file), None);
        let _ = std::fs::remove_file(file);
    }
}
