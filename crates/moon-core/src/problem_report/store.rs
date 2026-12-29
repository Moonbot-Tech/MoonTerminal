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

/// Validate the generated DD-MM-HHMM stem independently of the sibling extension.
fn report_stem(name: &str) -> bool {
    let Some(stamp) = name.strip_prefix("MoonTerminal-") else {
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

/// Only canonical report names and numbered pictures can identify a leftover stem.
fn generated_stem(base: &str) -> Option<&str> {
    let stem = if let Some(text) = base.strip_suffix(".txt") {
        text
    } else {
        let (stem, index) = base.strip_suffix(".png")?.rsplit_once('-')?;
        number(index)?;
        stem
    };
    report_stem(stem).then_some(stem)
}

/// Without a text or marker, require every entry to be a generated sibling of one report.
#[derive(Default)]
struct Inventory {
    names: Vec<String>,
    stems: Vec<String>,
    finished: bool,
    marker: bool,
    leftovers: bool,
}

impl Inventory {
    /// Do not classify a partial listing or follow any links.
    fn read(folder: &Path) -> io::Result<Self> {
        let mut files = Self::default();
        let mut orphan = None;
        let mut foreign = false;
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                foreign = true;
                continue;
            }
            let Ok(name) = entry.file_name().into_string() else {
                foreign = true;
                continue;
            };
            let base = atomic_base(&name);
            if base == UNFINISHED {
                files.marker |= name == UNFINISHED;
            } else if let Some(stem) = generated_stem(base) {
                foreign |= orphan.get_or_insert_with(|| stem.to_owned()) != stem;
                if base.ends_with(".txt") {
                    files.finished |= name == base;
                    files.stems.push(stem.to_owned());
                }
            } else {
                foreign = true;
                continue;
            }
            files.names.push(name);
        }
        files.leftovers = !foreign && !files.names.is_empty() && !files.finished;
        if files.leftovers && files.stems.is_empty() {
            files.stems.extend(orphan);
        }
        Ok(files)
    }
}

/// Remove only regular generated siblings. Leave a nonempty directory to its owner.
fn retire(folder: &Path, reserved: Option<&str>) -> io::Result<()> {
    retire_with(folder, reserved, |path| fs::remove_file(path))
}

/// Finish each deletion stage before removing the evidence needed to retry it.
fn retire_with(
    folder: &Path,
    reserved: Option<&str>,
    mut remove: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    if !folder.symlink_metadata()?.is_dir() {
        return Ok(());
    }
    let files = Inventory::read(folder)?;
    let mut stages = [Vec::new(), Vec::new(), Vec::new()];
    for name in files.names {
        let base = atomic_base(&name);
        if base != UNFINISHED
            && !generated_stem(base).is_some_and(|stem| {
                reserved.map_or_else(|| files.stems.iter().any(|s| s == stem), |s| s == stem)
            })
        {
            continue;
        }
        let stage = if name == UNFINISHED {
            2
        } else {
            usize::from(name.ends_with(".txt"))
        };
        stages[stage].push(name);
    }
    for stage in stages {
        let mut failure = None;
        for name in stage {
            if let Err(e) = remove(&folder.join(name)) {
                if e.kind() != io::ErrorKind::NotFound {
                    failure.get_or_insert(e);
                }
            }
        }
        if let Some(e) = failure {
            return Err(e);
        }
    }
    match fs::remove_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
        Err(e) if cfg!(windows) && e.raw_os_error() == Some(32) => Ok(()),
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
    let files = Inventory::read(&entry.path()).ok()?;
    let unfinished = files.marker || files.leftovers;
    (unfinished || files.finished).then(|| (number, entry.path(), unfinished))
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

/// The preview and saved attachments share the press clock.
fn stem(utc_ms: i64) -> String {
    let stamp = utc_stamp_compact(utc_ms);
    format!(
        "MoonTerminal-{}-{}-{}",
        &stamp[6..8],
        &stamp[4..6],
        &stamp[9..13]
    )
}

/// Public attachment name, independent of the private directory reservation.
pub fn file_name(utc_ms: i64) -> String {
    format!("{}.txt", stem(utc_ms))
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
    let name = stem(utc_ms);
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
