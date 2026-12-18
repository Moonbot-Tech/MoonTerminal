//! The pipe client against a pipe server of this test process: the core's own is a service's.

use std::os::windows::ffi::OsStrExt;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    FlushFileBuffers, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE,
    PIPE_TYPE_MESSAGE, PIPE_WAIT,
};

use super::{Attempt, exchange};
use crate::local_core::Error;

/// A pipe named as a core's for process `pid`, served by this process: it reads one request, hands
/// it to `answer` and writes back what that returns, once. The thread returns the request.
fn serve(
    pid: u32,
    answer: impl FnOnce(&[u8]) -> Vec<u8> + Send + 'static,
) -> std::thread::JoinHandle<Vec<u8>> {
    let name: Vec<u16> = std::ffi::OsStr::new(&format!(r"\\.\pipe\MoonBot-{pid}"))
        .encode_wide()
        .chain(Some(0))
        .collect();
    // SAFETY: the name is NUL-terminated; default security.
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT,
            1,
            65_536,
            65_536,
            0,
            std::ptr::null(),
        )
    };
    assert_ne!(pipe, INVALID_HANDLE_VALUE);
    // A raw handle is not `Send`; its number is.
    let pipe = pipe as usize;
    std::thread::spawn(move || {
        let pipe = pipe as HANDLE;
        let mut request = vec![0u8; 65_536];
        let mut n = 0;
        // SAFETY: the handle is this thread's alone; the buffers live through each call.
        unsafe {
            ConnectNamedPipe(pipe, std::ptr::null_mut());
            ReadFile(
                pipe,
                request.as_mut_ptr(),
                request.len() as u32,
                &mut n,
                std::ptr::null_mut(),
            );
            request.truncate(n as usize);
            let reply = answer(&request);
            WriteFile(
                pipe,
                reply.as_ptr(),
                reply.len() as u32,
                &mut n,
                std::ptr::null_mut(),
            );
            FlushFileBuffers(pipe);
            DisconnectNamedPipe(pipe);
            CloseHandle(pipe);
        }
        request
    })
}

/// One request goes out whole, as sent, and the reply comes back whole, one longer than the read
/// buffer too. Mutation: stop after the first read and the long reply is cut.
#[test]
fn a_command_and_its_reply_cross_the_pipe_whole() {
    let pid = std::process::id();
    let long = format!(r#"{{"ok":true,"note":"{}"}}"#, "x".repeat(50_000));
    let reply = long.clone().into_bytes();
    let server = serve(pid, move |_| reply);
    let deadline = Instant::now() + Duration::from_secs(10);
    let Ok(got) = exchange(pid, br#"{"command":"status"}"#, deadline) else {
        panic!("no reply");
    };
    assert_eq!(got.as_slice(), long.as_bytes());
    assert_eq!(server.join().unwrap(), br#"{"command":"status"}"#);
}

/// A pipe named as the core's but served by another process gets nothing: the keys would go to
/// whoever took the name. Here the name says process 4, and this test process serves it.
/// Mutation: drop the server check and the request reaches the squatter.
#[test]
fn a_pipe_served_by_another_process_gets_no_command() {
    let squatted = 4;
    let server = serve(squatted, |_| Vec::new());
    let deadline = Instant::now() + Duration::from_secs(5);
    match exchange(squatted, br#"{"command":"set-api-keys"}"#, deadline) {
        Err(Attempt::Again(Error::Local(said))) => assert!(said.contains("served by process")),
        Err(_) => panic!("refused for another reason"),
        Ok(_) => panic!("a reply from the wrong process"),
    }
    // The client closed without a word: the squatter read nothing.
    assert!(server.join().unwrap().is_empty());
}

/// A core whose pipe is not there yet is waited for, not refused.
#[test]
fn a_pipe_not_there_yet_is_tried_again() {
    let deadline = Instant::now() + Duration::from_millis(200);
    // No process has this id: Windows ids are multiples of four.
    assert!(matches!(
        exchange(4_000_001, b"{}", deadline),
        Err(Attempt::Again(_))
    ));
}
