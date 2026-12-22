//! The models that read text: PaddleOCR (Apache 2.0). They are large, so they do
//! not come with the setup: who wants more languages than Windows can read gets
//! them in the settings, and can remove them there. Reading happens on this PC.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::config::AppConfig;

pub(super) struct Model {
    pub(super) name: &'static str,
    page: &'static str,
    version: &'static str,
    /// Fingerprints (SHA-256) of the network and of the list of its signs.
    net: &'static str,
    signs: Option<&'static str>,
}

/// The first two do most of the work: where text is, and reading 50 languages.
/// Each of the others knows one more kind of writing.
#[rustfmt::skip]
pub(super) const MODELS: [Model; 9] = [
    Model {
        name: "find",
        page: "PP-OCRv6_small_det_onnx",
        version: "28fe5895c24fd108c19eb3e8479f4ab385fbfc62",
        net: "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e",
        signs: None,
    },
    Model {
        name: "main",
        page: "PP-OCRv6_small_rec_onnx",
        version: "b8f84f0b80c529de40b4fbb3544b84fa7233a513",
        net: "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634",
        signs: Some("ab078671bb49f06228eadccd34f1bb501e157f7a047095ffb943ba81512c77d1"),
    },
    Model {
        name: "latin",
        page: "latin_PP-OCRv5_mobile_rec_onnx",
        version: "89d3a50e2c27e2e7cceeab0e944c25c807d5db4f",
        net: "7888113072263cb471b93f66dd5e2ad70548dc526fa1ace760d0d973dd121498",
        signs: Some("0bbe984570f597af3638e50bdf2e8276f3ab26a61966096538b3b0d1849f5c84"),
    },
    Model {
        name: "cyrillic",
        page: "cyrillic_PP-OCRv5_mobile_rec_onnx",
        version: "2cef88145434beb8afa9dd82d77d799eb1ad7b29",
        net: "5371ee1ddaa7983cc62d0818d99e982b6804638c85e4f960d59a574094e172e5",
        signs: Some("5c76cc91fa98410178a09f498db10050d0ec1634a660053d3005ab7be581f501"),
    },
    Model {
        name: "korean",
        page: "korean_PP-OCRv5_mobile_rec_onnx",
        version: "5c6f574b8e2230adf4287b33e736d71b9fabd28e",
        net: "92f0b7785e64fc9090106a241cf4c1eb97472824558272751b88a2a4476d3a08",
        signs: Some("f757fa1c40e99edcf27e9cce879b93eb2a51fa46f5ef39095689b8c37dd75998"),
    },
    Model {
        name: "arabic",
        page: "arabic_PP-OCRv5_mobile_rec_onnx",
        version: "14aaedcd75825982689ecf5cd64ab33ee083215a",
        net: "799113ebf267fbe742deb99eb36e8d42c9ddc5291ceacf92add41b4d52a59110",
        signs: Some("21368419e6c016c31db55d316d59e11c128e1913e6e6fe10287084710043d3a6"),
    },
    Model {
        name: "hindi",
        page: "devanagari_PP-OCRv5_mobile_rec_onnx",
        version: "251aec19e36739540d35e2cc943f6aa7503b98e5",
        net: "cb789212ce96c69d3e74728ae4309d179281d68cb3945d0616b67cafab41c986",
        signs: Some("9bd172dd26440c8ce94d1cde5d5baea6aefdc7cf3c5c8492e0beedef656d4e54"),
    },
    Model {
        name: "thai",
        page: "th_PP-OCRv5_mobile_rec_onnx",
        version: "1d4adbbafb1034a2fd6618498575b81ea7b69f69",
        net: "27618be66018f8598ac0a526a593f9f1cebf794e7eded93428e8fb016e537f5f",
        signs: Some("f6ba7fefc38ca1ff398ddafa75d67d16e0b3757c4e6c833adffee98a981766c9"),
    },
    Model {
        name: "greek",
        page: "el_PP-OCRv5_mobile_rec_onnx",
        version: "8152b89d2ee0e1d4c92decab75fe75e5e3d836b6",
        net: "2acf17fcaea2bc81b878e311e6263b8885f48bb03796f75f9f30ed3242bbaa6d",
        signs: Some("17d85b2fe2d2f24cd4ab07bcbc33e0c126859b956ced36e281dc65e2d0c1f0bf"),
    },
];

pub(super) fn folder() -> PathBuf {
    AppConfig::app_data_dir().join("text")
}

impl Model {
    pub(super) fn net_in(&self, folder: &Path) -> PathBuf {
        folder.join(format!("{}.onnx", self.name))
    }

    pub(super) fn signs_in(&self, folder: &Path) -> PathBuf {
        folder.join(format!("{}.yml", self.name))
    }

    /// A file has its name only once it was checked.
    pub(super) fn is_there(&self, folder: &Path) -> bool {
        self.net_in(folder).exists() && (self.signs.is_none() || self.signs_in(folder).exists())
    }

    fn fetch(&self, folder: &Path) -> Result<(), String> {
        let files = [("onnx", self.net_in(folder), Some(self.net)), ("yml", self.signs_in(folder), self.signs)];
        for (kind, file, fingerprint) in files {
            let Some(fingerprint) = fingerprint.filter(|_| !file.exists()) else { continue };
            let url = format!("https://huggingface.co/PaddlePaddle/{}/resolve/{}/inference.{kind}", self.page, self.version);
            crate::updater::download_checked(&url, &file, fingerprint)?;
        }
        Ok(())
    }
}

/// Whether text can be read already.
pub(super) fn are_ready(folder: &Path) -> bool {
    MODELS[..2].iter().all(|m| m.is_there(folder))
}

/// How it stands with the models, for the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stand {
    Missing,
    /// So many percent are there.
    Coming(u32),
    There,
}

/// Bytes of all of them, for the progress.
const ALL: u64 = 92_450_000;

static BUSY: AtomicBool = AtomicBool::new(false);

pub fn stand() -> Stand {
    stand_in(&folder(), BUSY.load(Ordering::Acquire))
}

fn stand_in(folder: &Path, busy: bool) -> Stand {
    if busy {
        let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let bytes: u64 = files.filter_map(|f| Some(f.metadata().ok()?.len())).sum();
        return Stand::Coming((bytes * 100 / ALL).min(99) as u32);
    }
    if MODELS.iter().all(|m| m.is_there(folder)) { Stand::There } else { Stand::Missing }
}

/// Fetches what is missing, away from this thread. `done` hears whether it
/// worked. What arrived already is not fetched again after a failure.
pub fn get(done: impl FnOnce(bool) + Send + 'static) {
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        crate::win_ffi::lower_thread_priority();
        let fetched = fetch_all(&folder());
        if let Err(e) = &fetched {
            crate::log::warn("text", &format!("a model did not arrive: {e}"));
        }
        BUSY.store(false, Ordering::Release);
        done(fetched.is_ok());
    });
}

/// Windows reads text again then.
pub fn remove() {
    if !BUSY.load(Ordering::Acquire) {
        remove_from(&folder());
    }
}

/// Only our own files.
fn remove_from(folder: &Path) {
    for m in &MODELS {
        let _ = std::fs::remove_file(m.net_in(folder));
        let _ = std::fs::remove_file(m.signs_in(folder));
    }
    let _ = std::fs::remove_dir(folder);
}

fn fetch_all(folder: &Path) -> Result<(), String> {
    MODELS.iter().try_for_each(|m| m.fetch(folder))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_all_there_or_can_be_had() {
        let dir = crate::test_dir::TestDir::new("text_models");
        let folder = dir.join("text");
        assert_eq!(stand_in(&folder, false), Stand::Missing);
        std::fs::create_dir_all(&folder).unwrap();
        for m in &MODELS {
            std::fs::write(m.net_in(&folder), [0; 9]).unwrap();
            std::fs::write(m.signs_in(&folder), [0; 9]).unwrap();
        }
        assert_eq!((stand_in(&folder, false), stand_in(&folder, true)), (Stand::There, Stand::Coming(0)));
        remove_from(&folder);
        assert!(!folder.exists());
    }

    /// `cargo test models_arrive -- --ignored`: goes online, about 90 MB.
    #[test]
    #[ignore = "downloads the models"]
    fn models_arrive() {
        let dir = std::env::var("REWARP_TEXT_DIR").map(PathBuf::from).unwrap();
        fetch_all(&dir).unwrap();
        assert!(MODELS.iter().all(|m| m.is_there(&dir)));
    }
}
