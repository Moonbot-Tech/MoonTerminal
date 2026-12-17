//! The systems other than Windows and Linux: there is no console core to run on them, and every call
//! says so.

use std::io;
use std::path::Path;
use std::time::Duration;

/// Never made here.
pub(super) enum Process {}

impl Process {
    /// Not supported.
    pub(super) fn open(_pid: u32) -> io::Result<Self> {
        unsupported()
    }

    /// Never called.
    pub(super) fn pid(&self) -> u32 {
        match *self {}
    }

    /// Never called.
    pub(super) fn wait(&self, _timeout: Duration) -> io::Result<Option<u32>> {
        match *self {}
    }
}

/// No core runs here.
pub(super) fn running(_exe: &Path) -> Option<u32> {
    None
}

/// No core holds a file here.
pub(super) fn held(_path: &Path) -> bool {
    false
}

/// Not supported.
pub(super) fn spawn(_exe: &Path) -> io::Result<Process> {
    unsupported()
}

/// Not supported.
pub(super) fn ask_to_stop(_pid: u32) -> io::Result<()> {
    unsupported()
}

/// Not supported.
pub(super) fn udp_ports() -> io::Result<Vec<u16>> {
    unsupported()
}

/// Not supported.
pub(super) fn udp_owners(_port: u16) -> io::Result<Vec<u32>> {
    unsupported()
}

/// The one answer of this module.
fn unsupported<T>() -> io::Result<T> {
    Err(io::ErrorKind::Unsupported.into())
}
