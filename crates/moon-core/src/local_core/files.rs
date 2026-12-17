//! The files of a Windows core, the part of an install the administrator's half makes
//! (`sys::serve`): the program from its package, checked by the SHA-256 given, the settings, the
//! key and our marker in a new folder, and their deletion.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{Error, LocalCore, MARKER, Marker, PROGRAM, Package, export, free_port, read_marker};
use crate::config::TransportVersion;
use crate::core_move::key_packet::ConnectionPacket;
use crate::moonbot_windows;

/// Held while a folder is claimed and filled: until it is recorded, it and its port look free to
/// another thread that asks.
static CLAIMING: Mutex<()> = Mutex::new(());
/// The file a console core takes its connection key from at start, and then deletes.
pub(super) const KEY_FILE: &str = "MoonProtoSetup.key";

/// Put a core's files into a new folder under `root`, the program from `package`: the files of an
/// install. A failure leaves nothing behind.
pub(super) fn install_files(
    root: &Path,
    package: Package<'_>,
    settings: Option<&[u8]>,
    reserved: &[u16],
) -> Result<(LocalCore, Zeroizing<String>), Error> {
    let program = package.read()?;
    let _claiming = CLAIMING.lock().unwrap_or_else(|e| e.into_inner());
    let dir = claim_folder(root)?;
    let filled = fill(&dir, &program, settings, reserved);
    if filled.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    filled
}

/// Delete everything in `dir`, its marker last: a deletion that failed halfway can be repeated.
pub(super) fn remove_files(dir: &Path) -> Result<(), Error> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name() == MARKER {
            continue;
        }
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(std::fs::remove_dir_all(dir)?)
}

impl Package<'_> {
    /// The archive's bytes, checked against the checksum when there is one.
    fn read(self) -> Result<Vec<u8>, Error> {
        match self {
            Self::File(path) => {
                let size = std::fs::metadata(path)?.len();
                if size > moonbot_windows::MAX_BYTES {
                    return Err(Error::BadPackage(format!("{size} bytes")));
                }
                Ok(std::fs::read(path)?)
            }
            Self::Url { url, sha256 } => {
                // Nothing would check an archive without one.
                let sha256 = sha256.ok_or(Error::WrongChecksum)?;
                let bytes = moonbot_windows::download(url)
                    .map_err(|e| Error::Download(format!("{e:#}")))?;
                if Sha256::digest(&bytes).as_slice() != sha256 {
                    return Err(Error::WrongChecksum);
                }
                Ok(bytes)
            }
        }
    }
}

/// Make the first free `core-N` under `root`, marked as ours and unfinished. An unfinished one left
/// by an install that was cut off is cleared and used.
pub(super) fn claim_folder(root: &Path) -> Result<PathBuf, Error> {
    std::fs::create_dir_all(root)?;
    let mut number = 1;
    loop {
        let dir = root.join(format!("core-{number}"));
        match std::fs::create_dir(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if !matches!(read_marker(&dir), Some(Marker { port: None })) {
                    number += 1;
                    continue;
                }
                std::fs::remove_dir_all(&dir)?;
                std::fs::create_dir(&dir)?;
            }
            made => made?,
        }
        write_marker(&dir, None)?;
        return Ok(dir);
    }
}

/// Fill the claimed `dir`: the program, the settings, then the key.
pub(super) fn fill(
    dir: &Path,
    program: &[u8],
    settings: Option<&[u8]>,
    reserved: &[u16],
) -> Result<(LocalCore, Zeroizing<String>), Error> {
    moonbot_windows::unpack(program, dir).map_err(unpack_error)?;
    if !dir.join(PROGRAM).is_file() {
        return Err(Error::BadPackage(format!("no {PROGRAM} at its root")));
    }
    if let Some(settings) = settings {
        moonbot_windows::unpack(settings, dir).map_err(unpack_error)?;
    }
    let port = free_port(dir.parent(), reserved)?;
    let packet = ConnectionPacket::generate(Ipv4Addr::LOCALHOST, port, TransportVersion::V0)
        .map_err(|e| Error::Local(format!("{e:#}")))?;
    let key = export(&packet)?;
    write_key(dir, &key)?;
    let core = LocalCore {
        dir: dir.to_path_buf(),
        port,
    };
    Ok((core, key))
}

/// 64 hex digits as the 32 bytes they spell.
pub(super) fn decode_hex(hex: &str) -> Option<[u8; 32]> {
    let digit = |c: u8| char::from(c).to_digit(16);
    let mut bytes = [0; 32];
    if hex.len() != 64 {
        return None;
    }
    for (byte, pair) in bytes.iter_mut().zip(hex.as_bytes().chunks_exact(2)) {
        *byte = u8::try_from(digit(pair[0])? * 16 + digit(pair[1])?).ok()?;
    }
    Some(bytes)
}

/// Leave `key` for the core in `dir` to take in at its next start, and record its port.
pub(super) fn write_key(dir: &Path, key: &str) -> Result<(), Error> {
    let packet = ConnectionPacket::parse(key).ok_or(Error::BadKey)?;
    let file = dir.join(KEY_FILE);
    std::fs::write(&file, key.as_bytes())?;
    if let Err(e) = write_marker(dir, Some(packet.port)) {
        // The core must not move to a port nobody has a record of.
        let _ = std::fs::remove_file(file);
        return Err(e);
    }
    Ok(())
}

/// Why an archive did not unpack: the system refused a file, or the archive is not a good one.
pub(super) fn unpack_error(e: anyhow::Error) -> Error {
    let code = e
        .chain()
        .filter_map(|cause| cause.downcast_ref::<std::io::Error>())
        .find_map(std::io::Error::raw_os_error);
    let Some(code) = code else {
        return Error::BadPackage(format!("{e:#}"));
    };
    match Error::from(std::io::Error::from_raw_os_error(code)) {
        // Which file it was is in the whole chain.
        Error::Local(_) => Error::Local(format!("{e:#}")),
        named => named,
    }
}

/// Write the marker of `dir`.
pub(super) fn write_marker(dir: &Path, port: Option<u16>) -> Result<(), Error> {
    let text = serde_json::to_vec(&Marker { port }).map_err(|e| Error::Local(e.to_string()))?;
    Ok(std::fs::write(dir.join(MARKER), text)?)
}
