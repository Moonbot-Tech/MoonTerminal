//! The end of the terminal that its own close never sees: the end of the Windows session (a
//! shutdown, a restart or a log-off), and SIGTERM on Linux.
//!
//! A core on this computer is a service of the system (`backend::local_core`), and a service outlives
//! the terminal whatever ends it. The one that starts with the computer is meant to; the one that
//! stops with the terminal is not, and the terminal's own close (`window::quit_confirm`) is the only
//! other thing that stops it. So the terminal watches for these ends from the moment it has such a
//! core, and stops the cores that stop with it before it goes ([`stop_for_session_end`]): what the
//! system asks the service manager is read there, not the terminal's own state, since the end can
//! come at any moment.
//!
//! - **Windows.** The end of the session ends the terminal without any of the application's own
//!   quit steps, and a log-off stops no service. So one window nobody sees asks to be told early and
//!   stops the cores before it answers; while that lasts, Windows can show the user why it waits. A
//!   shutdown would stop the services anyway, through their preshutdown notice. A system that ends
//!   this process alone, as an installer may, leaves the cores be.
//! - **Linux.** systemd ends a desktop session's processes with SIGTERM, and a core is no process of
//!   the session but a system unit, so nothing else would stop it. The terminal catches SIGTERM,
//!   stops the cores, and then ends as the signal would have ended it.
//!
//! [`stop_for_session_end`]: crate::backend::local_core::stop_for_session_end

/// Watch for the end of the session from now on. Later calls do nothing.
#[cfg(not(any(windows, target_os = "linux")))]
pub(crate) fn watch() {}

/// Watch for the end of the session from now on. Later calls do nothing.
#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn watch() {
    static WATCH: std::sync::Once = std::sync::Once::new();
    WATCH.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("session-end".into())
            .spawn(|| {
                if let Err(e) = session::run() {
                    log::warn!("the end of the session is not watched: {e}");
                }
            });
        if let Err(e) = spawned {
            log::warn!("the end of the session is not watched: {e}");
        }
    });
}

#[cfg(windows)]
mod session {
    use rust_i18n::t;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy};
    use windows::Win32::System::Threading::SetProcessShutdownParameters;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, ENDSESSION_CLOSEAPP, GetMessageW, MSG,
        RegisterClassW, WINDOW_EX_STYLE, WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW,
        WS_OVERLAPPED,
    };
    use windows::core::{HSTRING, w};

    /// Where the terminal stands in the order processes are ended in: the highest goes first, and
    /// everything that does not ask has 0x280. First means the most time for the stop before the
    /// system ends the process.
    const ENDED_FIRST: u32 = 0x3ff;

    /// Make the window and serve it for as long as the process lives.
    pub(super) fn run() -> windows::core::Result<()> {
        // SAFETY: the class name is static, the procedure matches the class, and the window and its
        // messages stay on this thread.
        unsafe {
            SetProcessShutdownParameters(ENDED_FIRST, 0)?;
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(on_message),
                hInstance: instance,
                lpszClassName: w!("MoonTerminalSessionEnd"),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(windows::core::Error::from_win32());
            }
            // Never shown. Not a message-only window: the end of a session is not sent to those.
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class.lpszClassName,
                w!("MoonTerminal"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?;
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
        }
        Ok(())
    }

    /// Agree to the end of the session, then keep it waiting while the cores stop.
    unsafe extern "system" fn on_message(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let this_process_alone = lparam.0 as u32 & ENDSESSION_CLOSEAPP != 0;
        // SAFETY: `window` is the one this procedure was called for, on its own thread.
        unsafe {
            match message {
                WM_QUERYENDSESSION if !this_process_alone => {
                    let why = HSTRING::from(&*t!("local_core.state.stopping"));
                    let _ = ShutdownBlockReasonCreate(window, &why);
                    LRESULT(1)
                }
                WM_ENDSESSION if !this_process_alone => {
                    // Zero: somebody refused, and the session goes on.
                    if wparam.0 != 0 {
                        log::info!("the Windows session ends: stopping the cores on this computer");
                        crate::backend::local_core::stop_for_session_end();
                    }
                    let _ = ShutdownBlockReasonDestroy(window);
                    LRESULT(0)
                }
                _ => DefWindowProcW(window, message, wparam, lparam),
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod session {
    use std::io;
    use std::sync::atomic::{AtomicI32, Ordering};

    /// The write end of the pipe the signal handler wakes [`run`] through; -1 until it is open.
    static WAKE: AtomicI32 = AtomicI32::new(-1);

    /// Catch SIGTERM and wait for it for as long as the process lives. Once it comes, stop the cores
    /// and end the process as the signal would have.
    pub(super) fn run() -> io::Result<()> {
        let mut ends = [0; 2];
        // SAFETY: `ends` has room for the two descriptors `pipe2` writes.
        if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let [read_end, write_end] = ends;
        WAKE.store(write_end, Ordering::Release);
        // SAFETY: a zeroed `sigaction` with an empty mask is a valid one, and the handler does
        // nothing but `write`, which may be called from a signal handler.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_term as *const () as usize;
            libc::sigemptyset(&mut action.sa_mask);
            action.sa_flags = libc::SA_RESTART;
            if libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let mut byte = 0_u8;
        loop {
            // SAFETY: one byte is read into `byte`, which lives across the call.
            let read = unsafe { libc::read(read_end, (&raw mut byte).cast(), 1) };
            if read == 1 {
                break;
            }
            let error = io::Error::last_os_error();
            if read < 0 && error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        log::info!("SIGTERM: stopping the cores on this computer that stop with the terminal");
        crate::backend::local_core::stop_for_session_end();
        log::logger().flush();
        // SAFETY: back to the default action, the one a process that did not catch SIGTERM has, and
        // the signal again: the process ends with it.
        unsafe {
            libc::signal(libc::SIGTERM, libc::SIG_DFL);
            libc::raise(libc::SIGTERM);
        }
        Ok(())
    }

    /// The SIGTERM handler: wake [`run`]. Only async-signal-safe calls.
    extern "C" fn on_term(_: libc::c_int) {
        let wake = WAKE.load(Ordering::Acquire);
        if wake >= 0 {
            let byte = 1_u8;
            // SAFETY: one byte from `byte` to the pipe, which nothing but this handler writes to.
            unsafe { libc::write(wake, (&raw const byte).cast(), 1) };
        }
    }
}
