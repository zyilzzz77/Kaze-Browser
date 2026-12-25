//! One careful change of a file that another app may be writing too.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tempfile::NamedTempFile;

use super::{Refused, Unfit};

/// Another app's settings; the one we only read keeps a history as well.
pub(super) const MAX_BYTES: u64 = 4 * 1024 * 1024;
const BACKUP: &str = ".zephium-backup";
const ATTEMPTS: u32 = 2;
/// The app may be saving, and a virus scanner may hold a file for a moment.
const MOVES: u32 = 10;
const MOVE_PAUSE: Duration = Duration::from_millis(20);

/// Fills a new file.
type Fill<'a> = dyn Fn(&mut File, &[u8]) -> io::Result<()> + 'a;

/// `None` when there is no file.
pub(super) fn read(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, Refused> {
    match File::open(path) {
        Ok(file) => bytes_of(&file, limit).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(Refused::Unreadable),
    }
}

fn bytes_of(file: &File, limit: u64) -> Result<Vec<u8>, Refused> {
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Refused::Unreadable)?;
    if bytes.len() as u64 > limit {
        return Err(Refused::Unreadable);
    }
    Ok(bytes)
}

pub(super) fn read_text(path: &Path, limit: u64) -> Result<Option<String>, Refused> {
    read(path, limit)?
        .map(|bytes| String::from_utf8(bytes).map_err(|_| Refused::Unreadable))
        .transpose()
}

/// Puts what `edit` makes of the text in its place, keeping the old file
/// beside it. `edit` gets an empty text for no file, and answers `None` when
/// there is nothing to change. Answers where the old file went.
pub(super) fn change(
    path: &Path,
    edit: impl FnMut(&str) -> Result<Option<String>, Unfit>,
) -> Result<Option<PathBuf>, Refused> {
    change_with(path, edit, &fill)
}

pub(super) fn change_with(
    path: &Path,
    mut edit: impl FnMut(&str) -> Result<Option<String>, Unfit>,
    fill: &Fill<'_>,
) -> Result<Option<PathBuf>, Refused> {
    for _ in 0..ATTEMPTS {
        let target = target(path)?;
        let old = read(&target, MAX_BYTES)?;
        let text = match &old {
            Some(bytes) => std::str::from_utf8(bytes).map_err(|_| Refused::Unreadable)?,
            None => "",
        };
        let Some(new) = edit(text).map_err(|Unfit| Refused::Unreadable)? else {
            return Ok(None);
        };
        // We could not read it again, and so never take the entry out.
        if new.len() as u64 > MAX_BYTES {
            return Err(Refused::NotWritten);
        }
        let like = old.is_some().then_some(target.as_path());
        let backup = match &old {
            Some(bytes) => Some(keep(path, bytes, like, fill)?),
            None => None,
        };
        // Whole and on the disk before we look at the file for the last time.
        let new = beside(&target, new.as_bytes(), like, fill).map_err(|_| Refused::NotWritten)?;
        if put(new, &target, old.as_deref())? {
            return Ok(backup);
        }
    }
    Err(Refused::ChangedMeanwhile)
}

/// Copies the file as it is now. `None` when there is none.
pub(super) fn back_up(path: &Path, limit: u64) -> Result<Option<PathBuf>, Refused> {
    let Some(bytes) = read(path, limit)? else {
        return Ok(None);
    };
    keep(path, &bytes, Some(path), &fill).map(Some)
}

fn keep(
    path: &Path,
    bytes: &[u8],
    like: Option<&Path>,
    fill: &Fill<'_>,
) -> Result<PathBuf, Refused> {
    let backup = backup_of(path)?;
    let mut new = beside(&backup, bytes, like, fill).map_err(|_| Refused::NotWritten)?;
    for _ in 0..MOVES {
        match new.persist(&backup) {
            Ok(_) => return Ok(backup),
            Err(error) => new = error.file,
        }
        std::thread::sleep(MOVE_PAUSE);
    }
    Err(Refused::NotWritten)
}

/// A finished file in the folder of `path`, gone again unless it is moved.
/// Only those who may open `like` may open it, before anything is in it.
fn beside(
    path: &Path,
    bytes: &[u8],
    like: Option<&Path>,
    fill: &Fill<'_>,
) -> io::Result<NamedTempFile> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(folder)?;
    // An ordinary file from the start: one marked as temporary would keep the
    // mark, and Windows may leave such a file off the disk.
    let make = |path: &Path| {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true).open(path)
    };
    let mut new = tempfile::Builder::new().make_in(folder, make)?;
    #[cfg(windows)]
    if let Some(like) = like {
        super::access::copy(&File::open(like)?, new.as_file(), new.path())?;
    }
    #[cfg(not(windows))]
    let _ = like;
    fill(new.as_file_mut(), bytes)?;
    Ok(new)
}

fn fill(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    file.sync_all()
}

/// Moves `new` over `target` when that still holds `old`. `false` when it
/// does not: the app saved while we worked on what it had before.
fn put(mut new: NamedTempFile, target: &Path, old: Option<&[u8]>) -> Result<bool, Refused> {
    for _ in 0..MOVES {
        // Looked at again before each move, for what stopped the last one
        // may have been the app saving.
        match quiet(target) {
            Ok(held) => {
                // One that cannot be read any more is not what we read.
                if bytes_of(&held, MAX_BYTES).ok().as_deref() != old {
                    return Ok(false);
                }
                let mut moved = std::fs::rename(new.path(), target).is_ok();
                // Not every disk can replace a file that is open.
                drop(held);
                moved = moved || std::fs::rename(new.path(), target).is_ok();
                if moved {
                    new.disable_cleanup(true);
                    return Ok(true);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if old.is_some() {
                    return Ok(false);
                }
                // Never over a file that has just appeared.
                match new.persist_noclobber(target) {
                    Ok(_) => return Ok(true),
                    Err(error) => new = error.file,
                }
            }
            Err(_) => {}
        }
        std::thread::sleep(MOVE_PAUSE);
    }
    Err(Refused::NotWritten)
}

/// Opens it only while nobody is writing it, and keeps it so.
fn quiet(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
        options.share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0);
    }
    options.open(path)
}

/// Where the text really is, so that a link stays a link.
fn target(path: &Path) -> Result<PathBuf, Refused> {
    match std::fs::symlink_metadata(path) {
        Ok(found) if found.file_type().is_symlink() => {
            std::fs::canonicalize(path).map_err(|_| Refused::Unreadable)
        }
        _ => Ok(path.to_owned()),
    }
}

/// Beside the name the person knows, not beside what a link leads to.
fn backup_of(path: &Path) -> Result<PathBuf, Refused> {
    let mut name = path.file_name().ok_or(Refused::NotWritten)?.to_owned();
    name.push(BACKUP);
    Ok(path.with_file_name(name))
}
