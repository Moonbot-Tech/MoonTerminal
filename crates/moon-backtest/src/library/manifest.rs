//! The signed description of a published build.
//!
//! ```text
//! MoonBacktest 1 <build>
//! MoonBacktest.dll <bytes> <sha256>
//! libMoonBacktest.so <bytes> <sha256>
//! <ed25519 signature of the lines above, their line feeds included>
//! ```
//!
//! The channel of Windows and Linux names two files, that of macOS one: the signature is the last
//! line, whatever stands above it.

use ed25519_dalek::{Signature, VerifyingKey};

use super::{Build, InstallError};

/// One file of a build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FileEntry {
    name: String,
    /// Bytes in the file.
    pub(super) size: u64,
    /// Its SHA-256.
    pub(super) sha256: [u8; 32],
}

/// A description whose signature was checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Manifest {
    /// The build it describes.
    pub(super) build: Build,
    files: Vec<FileEntry>,
}

impl Manifest {
    /// Check the signature over every line above it as received, then read them.
    ///
    /// Args:
    ///     raw: The file's bytes, line endings untouched — they are signed too.
    ///     key: The publisher's Ed25519 public key.
    ///
    /// Returns:
    ///     The description, or why it is not one to act on.
    pub(super) fn verified(raw: &[u8], key: &[u8; 32]) -> Result<Self, InstallError> {
        let signed = raw
            .trim_ascii_end()
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map(|at| at + 1)
            .ok_or(InstallError::Format("nothing above the signature"))?;
        let (body, signature) = raw.split_at(signed);
        let signature = std::str::from_utf8(signature)
            .ok()
            .and_then(|text| hex::<64>(text.trim_end()))
            .ok_or(InstallError::Format("the signature line"))?;
        VerifyingKey::from_bytes(key)
            .and_then(|key| key.verify_strict(body, &Signature::from_bytes(&signature)))
            .map_err(|_| InstallError::Signature)?;
        Self::parse(body)
    }

    /// Read the signed lines.
    fn parse(body: &[u8]) -> Result<Self, InstallError> {
        let text = std::str::from_utf8(body).map_err(|_| InstallError::Format("not text"))?;
        let mut lines = text.lines().map(|line| line.split(' ').collect::<Vec<_>>());
        let build = match lines.next().as_deref() {
            Some(["MoonBacktest", "1", build]) => {
                Build::parse(build).ok_or(InstallError::Format("the build number"))?
            }
            _ => return Err(InstallError::Format("another format version")),
        };
        let files = lines
            .map(|line| match line[..] {
                [name, size, sha256] => Some(FileEntry {
                    name: name.to_owned(),
                    size: size.parse().ok()?,
                    sha256: hex(sha256)?,
                }),
                _ => None,
            })
            .collect::<Option<_>>()
            .ok_or(InstallError::Format("a file line"))?;
        Ok(Self { build, files })
    }

    /// The entry of one file, by its published name.
    pub(super) fn file(&self, name: &str) -> Option<&FileEntry> {
        self.files.iter().find(|file| file.name == name)
    }
}

/// Read exactly `N` bytes written as hexadecimal digits.
fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digits = text.as_bytes();
    if digits.len() != 2 * N {
        return None;
    }
    let digit = |byte: u8| char::from(byte).to_digit(16).map(|value| value as u8);
    let mut out = [0; N];
    for (byte, pair) in out.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}
