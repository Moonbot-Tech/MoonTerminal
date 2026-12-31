//! Publish a saved report in one paste, or open its folder in the platform file manager.

use std::{path::Path, process::Command};

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{clear_if_ours, copy, sequence, still_ours};
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{clear_if_ours, copy, sequence, still_ours};

/// Check whole path components without probing foreign files or depending on old files surviving.
#[cfg(any(windows, target_os = "macos"))]
fn in_reports(path: &Path, reports: &Path) -> bool {
    let mut parts = path.components();
    for expected in reports.components() {
        let Some(actual) = parts.next() else {
            return false;
        };
        if actual == expected {
            continue;
        }
        #[cfg(windows)]
        if win::same_component(actual, expected) {
            continue;
        }
        return false;
    }
    parts.as_path().file_name().is_some()
        && parts.all(|part| matches!(part, std::path::Component::Normal(_)))
}

/// The UI may retry a busy clipboard. All other failures must leave the copy action available.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyError {
    Busy,
    Failed,
}

/// Validate every file before taking ownership. Never turn a bad pair into a one-file copy.
#[cfg(any(windows, target_os = "macos"))]
fn validate(paths: &[&Path]) -> Result<(), CopyError> {
    let Some((text, pictures)) = paths.split_last() else {
        return Err(CopyError::Failed);
    };
    if text.extension().is_none_or(|ext| ext != "txt")
        || pictures
            .iter()
            .any(|path| path.extension().is_none_or(|ext| ext != "png"))
        || paths
            .iter()
            .any(|path| !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0))
    {
        return Err(CopyError::Failed);
    }
    Ok(())
}

/// Run on the worker. Explorer can report a nonzero exit even after opening the folder.
pub fn reveal(folder: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        Command::new("explorer").arg(folder).spawn().map(drop)
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        let status = Command::new("open").arg(folder).status()?;
        #[cfg(not(target_os = "macos"))]
        let status = {
            use std::{sync::mpsc, time::Duration};
            let mut child = Command::new("xdg-open").arg(folder).spawn()?;
            let (send, receive) = mpsc::channel();
            // Some file managers remain attached. Reap them when they eventually exit.
            std::thread::Builder::new().spawn(move || {
                let _ = send.send(child.wait());
            })?;
            match receive.recv_timeout(Duration::from_secs(2)) {
                Ok(result) => result?,
                Err(mpsc::RecvTimeoutError::Timeout) => return Ok(()),
                Err(err) => return Err(std::io::Error::other(err)),
            }
        };
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "folder opener exited with {status}"
            )))
        }
    }
}
