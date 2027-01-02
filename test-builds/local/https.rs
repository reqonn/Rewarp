//! Only for a test build without the internet: every request fails at once.

use std::fmt;
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
pub enum Fail {
    Status(u32),
    Windows(u32),
    Stopped,
    Other(String),
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Offline")
    }
}

#[derive(Clone, Copy)]
pub struct Patience {
    pub secs: u64,
    pub retries: u32,
}

pub fn get(_: &str, _: &str, _: Patience) -> Result<Vec<u8>, Fail> {
    Err(Fail::Stopped)
}

pub fn download(_: &str, _: &Path, _: Patience) -> Result<(), Fail> {
    Err(Fail::Stopped)
}

pub fn post_json(_: &str, _: &[u8], _: u64) -> Result<(), Fail> {
    Err(Fail::Stopped)
}

pub struct Ask<'a> {
    pub verb: &'a str,
    pub path: &'a str,
    pub headers: &'a str,
    pub body: &'a [u8],
}

#[derive(Debug, Default)]
pub struct Answer {
    pub status: u32,
    pub headers: String,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn is_fine(&self) -> bool {
        false
    }

    pub fn header(&self, _: &str) -> Option<&str> {
        None
    }
}

pub struct Line;

impl Line {
    pub fn to(_: &str, _: u16, _: bool, _: bool) -> Result<Self, Fail> {
        Err(Fail::Stopped)
    }

    pub fn ask(&self, _: &Ask, _: &mut dyn FnMut(usize) -> bool) -> Result<Answer, Fail> {
        Err(Fail::Stopped)
    }
}
