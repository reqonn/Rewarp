//! Only for a test build without the internet: nothing is kept.

pub fn keep_secret(_: &str, _: &str) -> Result<(), String> {
    Err("Offline".to_owned())
}

pub fn secret(_: &str) -> Option<String> {
    None
}

pub fn forget_secret() {}
