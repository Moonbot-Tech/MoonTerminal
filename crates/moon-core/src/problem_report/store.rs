//! Save finished reports in independently numbered folders and retain the clipboard owner.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::config::{paths, write_file_atomic};
use crate::util::utc_stamp_compact;

const KEEP: usize = 5;
const MAX_REPORT_BYTES: usize = 3_000_000;
static SAVING: Mutex<()> = Mutex::new(());

/// The UI has a dedicated recovery path for exhausted storage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveError {
    Full,
    Other,
}

impl From<io::Error> for SaveError {
    /// Include write, flush and rename failures, including Windows disk quota errors.
    fn from(error: io::Error) -> Self {
        if matches!(
            error.kind(),
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
        ) || (cfg!(windows) && matches!(error.raw_os_error(), Some(39 | 112 | 1295 | 1816)))
        {
            Self::Full
        } else {
            Self::Other
        }
    }
}

/// Preserve a successful write even if an older report could not be retired.
#[derive(Debug)]
pub struct Saved {
    pub number: u64,
    pub text: PathBuf,
    pub pictures: Vec<PathBuf>,
    pub prune_error: Option<SaveError>,
}

/// Never follow a link, use a lossy name, or reconstruct a different path from a number.
fn folders(dir: &Path) -> io::Result<Vec<(u64, PathBuf)>> {
    let mut list = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.bytes().all(|b| b.is_ascii_digit()) && entry.file_type()?.is_dir() {
            if let Ok(number) = name.parse::<u64>() {
                list.push((number, entry.path()));
            }
        }
    }
    list.sort_unstable_by(|a, b| b.cmp(a));
    Ok(list)
}

/// Creating the directory is the reservation, even when two callers chose the same number.
fn reserve(dir: &Path) -> io::Result<(u64, PathBuf)> {
    fs::create_dir_all(dir)?;
    let mut last = folders(dir)?.first().map_or(0, |p| p.0);
    loop {
        last = last.checked_add(1).ok_or(io::ErrorKind::InvalidData)?;
        let folder = dir.join(last.to_string());
        match fs::create_dir(&folder) {
            Ok(()) => return Ok((last, folder)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

/// A pinned folder counts as one of the five. Try the remaining victims after an error.
fn prune_in(dir: &Path, pinned: Option<u64>) -> io::Result<()> {
    let mut list = folders(dir)?;
    if let Some(number) = pinned {
        list.sort_by_key(|(n, _)| *n != number);
    }
    let mut failure = None;
    for (_, folder) in list.into_iter().skip(KEEP) {
        if let Err(e) = fs::remove_dir_all(folder) {
            if e.kind() != io::ErrorKind::NotFound {
                failure.get_or_insert(e);
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

/// Run retention separately when ownership of the clipboard changes.
pub fn prune(pinned: Option<u64>) -> Result<(), SaveError> {
    let _guard = SAVING.lock().map_err(|_| SaveError::Other)?;
    match prune_in(&paths::reports_dir(), pinned) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(Into::into),
    }
}

/// Unwrap the config writer's context without losing the operating system error.
fn atomic(path: &Path, bytes: &[u8]) -> Result<(), SaveError> {
    write_file_atomic(path, bytes, "problem report").map_err(|e| {
        e.downcast::<io::Error>()
            .map_or(SaveError::Other, SaveError::from)
    })
}

/// Use generated basenames only, so no picture can escape its reservation.
fn save_in(
    root: &Path,
    utc_ms: i64,
    report: &str,
    pictures: &[&[u8]],
    pinned: Option<u64>,
    mut write: impl FnMut(&Path, &[u8]) -> Result<(), SaveError>,
) -> Result<Saved, SaveError> {
    if report.len() > MAX_REPORT_BYTES {
        return Err(SaveError::Other);
    }
    let stamp = utc_stamp_compact(utc_ms);
    let name = format!(
        "MoonTerminal-{}-{}-{}",
        &stamp[6..8],
        &stamp[4..6],
        &stamp[9..13]
    );
    let (number, folder) = reserve(root)?;
    let text = folder.join(format!("{name}.txt"));
    let mut files = Vec::new();
    let result = (|| {
        write(&text, report.as_bytes())?;
        for (index, bytes) in pictures.iter().enumerate() {
            let path = folder.join(format!("{name}-{}.png", index + 1));
            write(&path, bytes)?;
            files.push(path);
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_dir_all(&folder);
        return Err(e);
    }
    Ok(Saved {
        number,
        text,
        pictures: files,
        prune_error: prune_in(root, pinned).err().map(Into::into),
    })
}

/// Blocking save of already cleaned text and covered PNGs. Serialize retention with active writes.
pub fn save(
    utc_ms: i64,
    report: &str,
    pictures: &[&[u8]],
    pinned: Option<u64>,
) -> Result<Saved, SaveError> {
    let _guard = SAVING.lock().map_err(|_| SaveError::Other)?;
    save_in(
        &paths::reports_dir(),
        utc_ms,
        report,
        pictures,
        pinned,
        atomic,
    )
}

#[cfg(test)]
mod tests;
