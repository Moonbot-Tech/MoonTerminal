//! The systems other than Windows and Linux: there is no console core to run on them, and every call
//! says so. [`super::install`] refuses before it gets here.

use std::io;
use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

use super::{Error, Holder, LocalCore, Package, Status};

/// A program that could not start reports nothing here.
pub(super) const EXIT_EXEC: Option<u32> = None;

/// No core is installed here.
pub(super) fn installed(_root: &Path) -> Vec<LocalCore> {
    Vec::new()
}

/// No root of cores here: the data folder's, which stays empty.
pub(super) fn default_root() -> PathBuf {
    crate::config::paths::local_cores_dir()
}

/// Not supported.
pub(super) fn install(
    _root: &Path,
    _package: Package<'_>,
    _settings: Option<&[u8]>,
    _reserved: &[u16],
) -> Result<(LocalCore, Option<Zeroizing<String>>), Error> {
    Err(Error::Unsupported)
}

/// Not supported.
pub(super) fn status(_core: &LocalCore) -> io::Result<Status> {
    unsupported()
}

/// Not supported.
pub(super) fn start(_core: &LocalCore) -> Result<(), Error> {
    Err(Error::Unsupported)
}

/// Not supported.
pub(super) fn stop(_core: &LocalCore) -> Result<(), Error> {
    Err(Error::Unsupported)
}

/// Not supported.
pub(super) fn keep_down(_core: &LocalCore) -> Result<(), Error> {
    Err(Error::Unsupported)
}

/// Not supported.
pub(super) fn uninstall(_core: &LocalCore) -> Result<(), Error> {
    Err(Error::Unsupported)
}

/// Not supported.
pub(super) fn udp_ports() -> io::Result<Vec<u16>> {
    unsupported()
}

/// Not supported.
pub(super) fn port_holder(_port: u16, _core: Option<u32>) -> io::Result<Holder> {
    unsupported()
}

/// The one answer of this module.
fn unsupported<T>() -> io::Result<T> {
    Err(io::ErrorKind::Unsupported.into())
}
