//! One bounded, windowless run of a client's command, and the opening of something in its window.

use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::Error;

/// For one command of a client. They take from a tenth of a second to a few; the rest is for a cold
/// start under an antivirus.
pub(super) const TIMEOUT: Duration = Duration::from_secs(30);
/// How often a running child is looked at.
const POLL: Duration = Duration::from_millis(20);
/// How long the output may trail the child's exit: a grandchild that inherited the pipe would
/// otherwise hold the caller for as long as it lives.
const OUTPUT_GRACE: Duration = Duration::from_secs(1);
/// The most of a client's message worth carrying to the user.
const MAX_MESSAGE: usize = 500;

/// Run `command` to its end, or kill it after `timeout`. A failing exit is [`Error::Refused`] with
/// what the program printed.
pub(super) fn run(mut command: Command, timeout: Duration) -> Result<(), Error> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let program = command.get_program().to_string_lossy().into_owned();
    let local = |e: std::io::Error| Error::Local(format!("run {program}: {e}"));
    let mut child = command.spawn().map_err(local)?;
    let stdout = child.stdout.take().map(read_all);
    let stderr = child.stderr.take().map(read_all);

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL),
            unfinished => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match unfinished {
                    Err(e) => local(e),
                    Ok(_) => Error::TimedOut,
                });
            }
        }
    };
    if status.success() {
        return Ok(());
    }
    let message = [stderr, stdout]
        .into_iter()
        .flatten()
        .filter_map(|output| output.recv_timeout(OUTPUT_GRACE).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
        .find(|text| !text.is_empty())
        .unwrap_or_else(|| status.to_string());
    Err(Error::Refused(message.chars().take(MAX_MESSAGE).collect()))
}

/// Show `target`, a file or a link, in `app`: the executable, or the bundle on macOS. `flags` go
/// before it on the executable's command line.
pub(super) fn open(app: &Path, flags: &[&str], target: &OsStr) -> Result<(), Error> {
    if cfg!(target_os = "macos") {
        // Returns as soon as the application has the target.
        let mut open = Command::new("/usr/bin/open");
        open.arg("-a").arg(app).arg(target);
        return run(open, TIMEOUT);
    }
    // Not waited for: the first start IS the application and lives as long as it does.
    Command::new(app)
        .args(flags)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| Error::Local(format!("start {}: {e}", app.display())))
}

/// Drain `stream` on its own thread, so a full pipe never blocks the child, and send what it held.
fn read_all(mut stream: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stream.read_to_end(&mut bytes);
        let _ = tx.send(bytes);
    });
    rx
}

#[cfg(test)]
mod tests;
