//! Finds out why a clip cannot be opened, so that the user reads what is wrong with it and what
//! helps. Takes its time: not for the window's own thread.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use windows::Win32::Foundation::{
    ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME, ERROR_CRC, ERROR_DEVICE_NOT_CONNECTED, ERROR_FILE_CORRUPT, ERROR_GEN_FAILURE,
    ERROR_HOST_UNREACHABLE, ERROR_IO_DEVICE, ERROR_LOCK_VIOLATION, ERROR_NETNAME_DELETED, ERROR_NETWORK_UNREACHABLE, ERROR_NOT_READY,
    ERROR_NO_SUCH_DEVICE, ERROR_SECTOR_NOT_FOUND, ERROR_SHARING_VIOLATION, WIN32_ERROR,
};

use super::video_reader::missing_decoder;
use crate::clip_file::{what_it_lacks, Lacks};
use crate::library::rights::is_being_written;

/// What is wrong with the file of a clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fault {
    /// It was moved, renamed or deleted.
    Gone,
    /// The whole drive is away.
    NoDrive,
    /// Only the cloud has it, and it cannot be fetched.
    InCloud,
    /// Windows does not let us at it.
    Forbidden,
    /// Another program keeps it to itself.
    InUse,
    /// Another program is still writing it.
    Growing,
    /// The drive can no longer read it.
    BadDrive,
    /// There is nothing in it, or only zeros: the PC went off before the rest was on the drive.
    Empty,
    /// Its end is missing, and with it the list of all pictures.
    Unfinished,
    /// It is no video, or of a kind that Windows cannot play.
    OtherKind,
    OnlySound,
    /// Windows has no decoder for this format: "HEVC" or "AV1".
    NoDecoder(&'static str),
    /// It looks whole, but its pictures cannot be read.
    Damaged,
}

/// Why a clip that does not open does not. Never says that nothing is wrong.
pub fn find_fault(clip: &Path) -> Fault {
    look_at(clip).unwrap_or_else(|e| fault_of(&e, clip))
}

fn look_at(clip: &Path) -> io::Result<Fault> {
    let len = fs::metadata(clip)?.len();
    let mut file = File::open(clip)?;
    if is_being_written(clip) {
        return Ok(Fault::Growing);
    }
    if is_blank(&mut file, len)? {
        return Ok(Fault::Empty);
    }
    Ok(match what_it_lacks(clip)? {
        Lacks::Format => Fault::OtherKind,
        Lacks::Index => Fault::Unfinished,
        Lacks::Video => Fault::OnlySound,
        Lacks::Pictures => Fault::Empty,
        Lacks::Nothing => missing_decoder(clip).map_or(Fault::Damaged, Fault::NoDecoder),
    })
}

/// Whether nothing but zeros can be found in it. Looks at a few places, the start among them.
fn is_blank(file: &mut File, len: u64) -> io::Result<bool> {
    const PLACES: u64 = 16;
    const AT_EACH: u64 = 4096;
    for place in 0..PLACES {
        file.seek(SeekFrom::Start(len / PLACES * place))?;
        let mut bytes = Vec::new();
        file.by_ref().take(AT_EACH).read_to_end(&mut bytes)?;
        if bytes.iter().any(|byte| *byte != 0) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn is_any(e: &io::Error, codes: &[WIN32_ERROR]) -> bool {
    e.raw_os_error().is_some_and(|code| codes.iter().any(|one| one.0 == code as u32))
}

fn fault_of(e: &io::Error, clip: &Path) -> Fault {
    /// All errors of the programs that keep files in a cloud.
    const CLOUD: std::ops::RangeInclusive<i32> = 358..=404;
    let away = [
        ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME, ERROR_NETNAME_DELETED, ERROR_NETWORK_UNREACHABLE, ERROR_HOST_UNREACHABLE,
        ERROR_NOT_READY, ERROR_DEVICE_NOT_CONNECTED, ERROR_NO_SUCH_DEVICE,
    ];
    let broken = [ERROR_CRC, ERROR_IO_DEVICE, ERROR_SECTOR_NOT_FOUND, ERROR_FILE_CORRUPT, ERROR_GEN_FAILURE];
    let has_drive = || clip.ancestors().last().is_none_or(|drive| drive.as_os_str().is_empty() || drive.exists());
    match e.kind() {
        _ if is_any(e, &away) => Fault::NoDrive,
        _ if is_any(e, &broken) => Fault::BadDrive,
        _ if is_any(e, &[ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION]) => Fault::InUse,
        _ if e.raw_os_error().is_some_and(|code| CLOUD.contains(&code)) => Fault::InCloud,
        io::ErrorKind::NotFound => if has_drive() { Fault::Gone } else { Fault::NoDrive },
        io::ErrorKind::PermissionDenied => Fault::Forbidden,
        _ => Fault::Damaged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip_file::test_files::in_parts;
    use crate::test_dir::TestDir;
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_CLOUD_FILE_NETWORK_UNAVAILABLE};

    #[test]
    fn it_is_found_out_why_a_clip_does_not_open() {
        let dir = TestDir::new("faults");
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            path
        };
        let whole = in_parts(&[(0, &[100, 20])]);
        let begins = |tag: &[u8]| whole.windows(4).position(|w| w == tag).unwrap() - 4;
        // The pictures of a file whose index would have come at the end.
        let no_index = [&whole[..begins(b"moov")], &[0, 1, 0, 0], b"mdat", &[5; 900]].concat();
        let cases = [
            (file("nothing.mp4", &[]), Fault::Empty),
            (file("zeros.mp4", &[0; 100_000]), Fault::Empty),
            (file("only the head.mp4", &whole[..begins(b"moof")]), Fault::Empty),
            (file("no index.mp4", &no_index), Fault::Unfinished),
            (file("words.mp4", b"some words in a file that is called a video"), Fault::OtherKind),
            (file("no picture in it.mp4", &whole), Fault::Damaged),
            (dir.join("gone.mp4"), Fault::Gone),
            (dir.join("no folder/gone.mp4"), Fault::Gone),
            ("Q:/no drive/clip.mp4".into(), Fault::NoDrive),
        ];
        for (path, fault) in cases {
            assert_eq!(find_fault(&path), fault, "{}", path.display());
        }
    }

    #[test]
    fn other_programs_and_drives_are_to_blame_too() {
        let dir = TestDir::new("faults-of-others");
        let clip = dir.join("clip.mp4");
        fs::write(&clip, in_parts(&[(0, &[100])])).unwrap();
        let held = OpenOptions::new().read(true).share_mode(0).open(&clip).unwrap();
        assert_eq!(find_fault(&clip), Fault::InUse);
        drop(held);
        let writer = OpenOptions::new().append(true).open(&clip).unwrap();
        assert_eq!(find_fault(&clip), Fault::Growing);
        drop(writer);
        let of = |code: WIN32_ERROR| fault_of(&io::Error::from_raw_os_error(code.0 as i32), &clip);
        assert_eq!([ERROR_CRC, ERROR_IO_DEVICE].map(of), [Fault::BadDrive; 2]);
        assert_eq!([ERROR_NOT_READY, ERROR_BAD_NETPATH].map(of), [Fault::NoDrive; 2]);
        assert_eq!(of(ERROR_CLOUD_FILE_NETWORK_UNAVAILABLE), Fault::InCloud);
        assert_eq!(of(ERROR_ACCESS_DENIED), Fault::Forbidden);
    }
}
