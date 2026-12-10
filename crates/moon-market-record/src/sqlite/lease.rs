//! Process-local reservations for SQLite writers and recorder directories.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

static OPEN_PATHS: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

/// Clones keep the whole reservation alive until the last SQLite worker has closed.
#[derive(Clone)]
pub(crate) struct PathLease {
    _reserved: Arc<Reserved>,
}

/// The physical paths claimed in one operation.
struct Reserved(HashSet<PathBuf>);

impl PathLease {
    /// Reserve a single database. Each in-memory connection owns its own store.
    pub(crate) fn acquire(path: &Path) -> io::Result<Option<Self>> {
        if path == Path::new(":memory:") {
            return Ok(None);
        }
        Self::acquire_many([path]).map(Some)
    }

    /// Claim every path at once, before any SQLite connection can create or mutate a file.
    pub(crate) fn acquire_many<const N: usize>(paths: [&Path; N]) -> io::Result<Self> {
        let keys: HashSet<_> = paths
            .into_iter()
            .map(physical_path)
            .collect::<io::Result<_>>()?;
        if keys.len() != N {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "database paths alias each other",
            ));
        }
        let mut open = OPEN_PATHS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !open.is_disjoint(&keys) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "database already has a writer",
            ));
        }
        open.extend(keys.iter().cloned());
        Ok(Self {
            _reserved: Arc::new(Reserved(keys)),
        })
    }
}

/// Resolve aliases before creating a database, including case-folding on Windows.
fn physical_path(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let canonical = match absolute.canonicalize() {
        Ok(existing) => existing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = absolute
                .parent()
                .ok_or_else(|| io::Error::other("missing database parent"))?;
            let name = absolute
                .file_name()
                .ok_or_else(|| io::Error::other("missing database filename"))?;
            if absolute.symlink_metadata().is_ok() {
                return Err(error);
            }
            parent.canonicalize()?.join(name)
        }
        Err(error) => return Err(error),
    };
    #[cfg(windows)]
    let canonical = PathBuf::from(canonical.as_os_str().to_ascii_lowercase());
    Ok(canonical)
}

impl Drop for Reserved {
    /// Release the entire group together after the last worker has finished.
    fn drop(&mut self) {
        let mut open = OPEN_PATHS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for path in &self.0 {
            open.remove(path);
        }
    }
}
