//! Save finished reports in independently numbered folders and retain the clipboard owner.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::MAX_REPORT_BYTES;
use crate::config::{paths, write_file_atomic};
use crate::util::utc_stamp_compact;

const KEEP: usize = 5;
const UNFINISHED: &str = ".moonterminal-unfinished";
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
    if ![a, b, c, d, e, f, g, h].iter().all(|v| v.is_ascii_digit()) {
        return false;
    }
    let pair = |x: &u8, y: &u8| (x - b'0') * 10 + (y - b'0');
    let days = match pair(c, d) {
        2 => 29,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return false,
    };
    (1..=days).contains(&pair(a, b)) && pair(e, f) < 24 && pair(g, h) < 60
}

/// Only canonical positive decimal names are reservations, even when listing them fails.
fn number(name: &str) -> Option<u64> {
    let n = name.parse::<u64>().ok()?;
    (n > 0 && name == n.to_string()).then_some(n)
}

/// Strip only the atomic writer's canonical process suffix.
fn atomic_base(name: &str) -> &str {
    match name.rsplit_once(".tmp.") {
        Some((base, pid)) if number(pid).is_some_and(|n| u32::try_from(n).is_ok()) => base,
        _ => name,
    }
}

/// Match the text and picture sequence for this report only.
fn generated(base: &str, stem: &str) -> bool {
    base.strip_prefix(stem).is_some_and(|tail| {
        tail == ".txt"
            || tail
                .strip_prefix('-')
                .and_then(|n| n.strip_suffix(".png"))
                .and_then(number)
                .is_some()
    })
}

/// Remove only regular generated siblings. Leave a nonempty directory to its owner.
fn retire(folder: &Path, reserved: Option<&str>) -> io::Result<()> {
    if !folder.symlink_metadata()?.is_dir() {
        return Ok(());
    }
    let mut files = Vec::new();
    let mut stems = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if reserved.is_none() {
            let base = atomic_base(&name);
            if report_name(base) {
                stems.push(base.trim_end_matches(".txt").to_owned());
            }
        }
        files.push(name);
    }
    if let Some(stem) = reserved {
        stems.push(stem.into());
    }
    for name in files {
        let base = atomic_base(&name);
        if base != UNFINISHED && !stems.iter().any(|stem| generated(base, stem)) {
            continue;
        }
        match fs::remove_file(folder.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    match fs::remove_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
        result => result,
    }
}

/// Require a complete listing before classifying a folder, even if a marker was seen first.
fn report_folder(entry: fs::DirEntry) -> Option<(u64, PathBuf, bool)> {
    let name = entry.file_name();
    let name = name.to_str()?;
    let number = number(name)?;
    if !entry.file_type().ok()?.is_dir() {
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
    let mut last = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if let Some(n) = entry.file_name().to_str().and_then(number) {
            last = last.max(n);
        }
    }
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
fn prune_in(dir: &Path, pinned: Option<u64>, saved: Option<u64>) -> io::Result<()> {
    let mut list = folders(dir)?;
    list.sort_by_key(|(n, _, _)| Some(*n) != pinned && Some(*n) != saved);
    let mut failure = None;
    let mut retained = 0;
    for (n, folder, unfinished) in list {
        if Some(n) == saved || (!unfinished && retained < KEEP) {
            retained += 1;
            continue;
        }
        if let Err(e) = retire(&folder, None) {
            if e.kind() != io::ErrorKind::NotFound {
                failure.get_or_insert(e);
            }
        }
    }
    failure.map_or(Ok(()), Err)
}

/// Blocks behind any running save. Run on a worker when clipboard ownership changes.
pub fn prune(pinned: Option<u64>) -> Result<(), SaveError> {
    let _guard = SAVING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match prune_in(&paths::reports_dir(), pinned, None) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(Into::into),
    }
}

/// Retry transient sharing violations at both publication boundaries.
fn retry(
    mut publish: impl FnMut() -> io::Result<()>,
    wait: impl Fn(std::time::Duration),
) -> io::Result<()> {
    for delay in [25, 50, 100] {
        match publish() {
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
    publish()
}

/// The atomic writer removes its temporary sibling on a failed rename.
fn publish_file(
    mut write: impl FnMut() -> anyhow::Result<()>,
    wait: impl Fn(std::time::Duration),
) -> io::Result<()> {
    retry(
        || write().map_err(|e| e.downcast::<io::Error>().unwrap_or_else(io::Error::other)),
        wait,
    )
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
        publish_file(
            || write(&text, report.as_bytes(), "problem report"),
            std::thread::sleep,
        )?;
        for (index, bytes) in pictures.iter().enumerate() {
            let path = folder.join(format!("{name}-{}.png", index + 1));
            publish_file(|| write(&path, bytes, "problem report"), std::thread::sleep)?;
            files.push(path);
        }
        retry(|| fs::remove_file(&mark), std::thread::sleep)?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = retire(&folder, Some(&name));
        return Err(e);
    }
    Ok(Saved {
        number,
        text,
        pictures: files,
        prune_error: prune_in(root, pinned, Some(number)).err().map(Into::into),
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
