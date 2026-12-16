//! `moonterminal mcp-stdio` and `moonterminal agent …`: this executable as a client of the terminal
//! that is already running (`moon_ai::mcp::local`).
//!
//! An AI client starts the first as its MCP server; the second answers one question per run. Both
//! only reach the running terminal's local channel: they open no window, setting, key, log or
//! database and take no install lock, so they run beside the terminal, as many as there are clients.

use moon_ai::mcp::local;

use crate::backend::ai_access;

/// The argument an AI client starts this executable with.
pub(crate) const MCP_STDIO: &str = "mcp-stdio";
/// The command line over the same channel.
const AGENT: &str = "agent";

/// Run as a client when the command line asks for it.
///
/// Call first in `main`, before anything reads or writes this installation.
///
/// Returns:
///     The exit code, or `None` for every other launch. The caller exits with it at once: a read
///     of stdin may still be waiting on its own thread.
pub(crate) fn run_if_asked() -> Option<i32> {
    // `args_os`: an argument that is not Unicode belongs to some other mode and must not panic here.
    let mut args = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned());
    let mode = args
        .next()
        .filter(|mode| mode == MCP_STDIO || mode == AGENT)?;
    let done = if mode == AGENT {
        #[cfg(windows)]
        use_callers_console();
        ai_access::program().and_then(|program| local::agent(&program, args))
    } else {
        ai_access::program().and_then(|program| local::mcp_stdio(&program, args))
    };
    Some(done.unwrap_or_else(|e| {
        use std::io::Write;
        // Not `eprintln!`, which panics when the client has closed stderr.
        let _ = writeln!(std::io::stderr(), "moonterminal {mode}: {e:#}");
        1
    }))
}

/// Write to the console the command was typed in. A program built for windows is given none, so
/// without this an answer asked for by hand would vanish; a redirected or piped output stays as it
/// is. The shell does not wait for such a program, so the answer follows the next prompt.
#[cfg(windows)]
fn use_callers_console() {
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    // SAFETY: neither call takes a pointer. Attaching replaces only the standard handles this
    // process was started without.
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|out| !out.is_invalid()) {
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS).is_ok() {
            println!();
        }
    }
}
