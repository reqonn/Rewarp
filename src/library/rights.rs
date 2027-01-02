//! What to do when Windows does not let Rewarp change a clip.

use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

/// What the user is told when Windows says no.
pub const REFUSED: &str = "Windows does not let Rewarp change this clip";

/// Whether Windows refused it for want of rights.
pub fn is_refusal(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(5)
}

/// Whether it did not work because somebody else has the file open.
pub fn is_in_use(e: &std::io::Error) -> bool {
    e.raw_os_error().is_some_and(|code| [32, 33].contains(&code))
}

/// Whether another program has the file open to write into it. Asks for it in a
/// way that only works if nobody does.
pub fn is_being_written(file: &Path) -> bool {
    File::options().read(true).share_mode(FILE_SHARE_READ.0).open(file).is_err_and(|e| is_in_use(&e))
}

/// Does it as soon as nobody else has the file open, as a player that is just
/// closing, but does not wait long.
pub fn when_free<T>(mut work: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let give_up = Instant::now() + Duration::from_secs(5);
    loop {
        match work() {
            Err(e) if is_in_use(&e) && Instant::now() < give_up => {
                std::thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
}
