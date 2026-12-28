//! Save finished reports in independently numbered folders and retain the clipboard owner.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::config::{paths, write_file_atomic};
use crate::util::utc_stamp_compact;

const KEEP: usize = 5;
const UNFINISHED: &str = ".moonterminal-unfinished";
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

/// Only a regular report with the generated DD-MM-HHMM basename establishes ownership.
fn report_name(name: &str) -> bool {
    let Some(stamp) = name
        .strip_prefix("MoonTerminal-")
        .and_then(|n| n.strip_suffix(".txt"))
    else {
        return false;
    };
    let [a, b, b'-', c, d, b'-', e, f, g, h] = stamp.as_bytes() else {
        return false;
    };
    [a, b, c, d, e, f, g, h].iter().all(|v| v.is_ascii_digit())
}

/// Require a complete listing before classifying a folder, even if a marker was seen first.
fn report_folder(entry: fs::DirEntry) -> Option<(u64, PathBuf, bool)> {
    let name = entry.file_name();
    let name = name.to_str()?;
    let number = name.parse::<u64>().ok()?;
    if number == 0 || name != number.to_string() || !entry.file_type().ok()?.is_dir() {
        return None;
    }
    let mut finished = false;
    let mut unfinished = false;
    for item in fs::read_dir(entry.path()).ok()? {
        let item = item.ok()?;
        if item.file_type().ok()?.is_file() {
            let name = item.file_name();
            unfinished |= name == UNFINISHED;
            finished |= name.to_str().is_some_and(report_name);
        }
    }
    (unfinished || finished).then(|| (number, entry.path(), unfinished))
}

/// Only failure to open the root prevents saving. Ignore inaccessible or vanished children.
fn folders(dir: &Path) -> io::Result<Vec<(u64, PathBuf, bool)>> {
    let mut list: Vec<_> = fs::read_dir(dir)?
        .flatten()
        .filter_map(report_folder)
        .collect();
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

/// Called under the save lock. Abandoned writes never displace a finished report.
fn prune_in(dir: &Path, pinned: Option<u64>) -> io::Result<()> {
    let mut list = folders(dir)?;
    if let Some(number) = pinned {
        list.sort_by_key(|(n, _, _)| *n != number);
    }
    let mut failure = None;
    let mut retained = 0;
    for (_, folder, unfinished) in list {
        if !unfinished && retained < KEEP {
            retained += 1;
            continue;
        }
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
    let _guard = SAVING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match prune_in(&paths::reports_dir(), pinned) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(Into::into),
    }
}

/// Unwrap the config writer's context without losing the operating system error.
fn atomic(result: anyhow::Result<()>) -> Result<(), SaveError> {
    result.map_err(|e| {
        e.downcast::<io::Error>()
            .map_or(SaveError::Other, SaveError::from)
    })
}

/// A scanner can hold the finished marker briefly without delete sharing on Windows.
fn finish_mark(
    mut remove: impl FnMut() -> io::Result<()>,
    wait: impl Fn(std::time::Duration),
) -> io::Result<()> {
    for delay in [25, 50, 100] {
        match remove() {
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::WouldBlock
                ) || (cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33))) =>
            {
                wait(std::time::Duration::from_millis(delay));
            }
            result => return result,
        }
    }
    remove()
}

/// Use generated basenames only, so no picture can escape its reservation.
fn save_in(
    root: &Path,
    utc_ms: i64,
    report: &str,
    pictures: &[&[u8]],
    pinned: Option<u64>,
    mut write: impl FnMut(&Path, &[u8], &str) -> anyhow::Result<()>,
) -> Result<Saved, SaveError> {
    let _guard = SAVING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let mark = folder.join(UNFINISHED);
        fs::File::create_new(&mark)?;
        atomic(write(&text, report.as_bytes(), "problem report"))?;
        for (index, bytes) in pictures.iter().enumerate() {
            let path = folder.join(format!("{name}-{}.png", index + 1));
            atomic(write(&path, bytes, "problem report"))?;
            files.push(path);
        }
        finish_mark(|| fs::remove_file(&mark), std::thread::sleep)?;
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
    save_in(
        &paths::reports_dir(),
        utc_ms,
        report,
        pictures,
        pinned,
        write_file_atomic,
    )
}

#[cfg(test)]
mod tests;
