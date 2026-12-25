//! The app's texts in other languages. The English text is the key; one that
//! is missing stays English.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::config::AppLanguage;

mod texts;

use texts::TEXTS;

pub fn tr(lang: AppLanguage, en: &'static str) -> &'static str {
    tr_dyn(lang, en)
}

pub fn tr_dyn(lang: AppLanguage, en: &str) -> &str {
    let lang = spoken(lang);
    let Some((de, el)) = (lang != AppLanguage::English).then(|| find(en)).flatten() else { return en };
    if lang == AppLanguage::Greek { el } else { de }
}

/// The language that is seen: as long as nobody chose one, that of Windows.
pub fn spoken(lang: AppLanguage) -> AppLanguage {
    if lang == AppLanguage::Windows { of_windows() } else { lang }
}

/// The language Windows shows itself in. Looked up once: it only changes after
/// signing in again.
fn of_windows() -> AppLanguage {
    static FOUND: OnceLock<AppLanguage> = OnceLock::new();
    // SAFETY: only asks.
    *FOUND.get_or_init(|| from_windows(unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() }))
}

/// The lower ten bits of Windows' number say which language it is, the others
/// of which country.
fn from_windows(id: u16) -> AppLanguage {
    match id & 0x3FF {
        0x07 => AppLanguage::Deutsch,
        0x08 => AppLanguage::Greek,
        _ => AppLanguage::English,
    }
}

/// German and Greek.
fn find(en: &str) -> Option<(&'static str, &'static str)> {
    static BY_ENGLISH: OnceLock<HashMap<&str, (&str, &str)>> = OnceLock::new();
    BY_ENGLISH.get_or_init(|| TEXTS.iter().map(|&(en, de, el)| (en, (de, el))).collect()).get(en).copied()
}

#[cfg(test)]
mod tests {
    use super::{find, from_windows, TEXTS};
    use crate::config::AppLanguage;
    use std::path::{Path, PathBuf};

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                rust_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// Reads the string literal that starts right after the opening quote,
    /// undoing the escapes the UI code uses.
    fn read_literal(s: &str) -> Option<String> {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'u' => {
                        let hex: String = chars.by_ref().skip(1).take_while(|c| *c != '}').collect();
                        out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                    }
                    other => out.push(other),
                },
                c => out.push(c),
            }
        }
        None
    }

    #[test]
    fn windows_tells_the_language() {
        // Germany, Austria, Greece, the United States, France.
        for (id, want) in [(0x0407, AppLanguage::Deutsch), (0x0C07, AppLanguage::Deutsch), (0x0408, AppLanguage::Greek), (0x0409, AppLanguage::English), (0x040C, AppLanguage::English)] {
            assert_eq!(from_windows(id), want, "{id:x}");
        }
    }

    #[test]
    fn no_text_is_listed_twice_or_left_empty() {
        let mut seen = std::collections::HashSet::new();
        for (en, de, el) in TEXTS {
            assert!(seen.insert(en), "twice: {en:?}");
            assert!(!de.is_empty() && !el.is_empty(), "empty: {en:?}");
        }
    }

    /// Every `tr_ui("...")` literal in the UI is in the list.
    #[test]
    fn ui_strings_are_translated() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/bin/rewarp");
        let mut files = vec![root.join("ui.rs")];
        rust_files(&root.join("ui"), &mut files);
        let mut missing = Vec::new();
        for f in &files {
            let src = std::fs::read_to_string(f).unwrap();
            for (i, _) in src.match_indices("tr_ui(") {
                let rest = src[i + "tr_ui(".len()..].trim_start();
                let Some(lit) = rest.strip_prefix('"').and_then(read_literal) else { continue };
                if find(&lit).is_none() {
                    missing.push(format!("{lit:?} ({})", f.display()));
                }
            }
        }
        assert!(missing.is_empty(), "untranslated UI strings:\n{}", missing.join("\n"));
    }
}
