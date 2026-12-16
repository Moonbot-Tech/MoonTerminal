//! The end of the Windows session: a shutdown, a restart or a log-off while the terminal is open.
//!
//! Windows then ends the terminal without any of the application's own quit steps, and a console
//! core a few seconds after telling it, which is less than a core needs to save. So one window
//! nobody sees asks to be told early and stops the cores on this computer before it answers; while
//! that lasts, Windows can show the user why it waits. It exists only in a terminal that has such a
//! core. A system that ends this process alone, as an installer may, leaves the cores be.

/// Watch for the end of the session from now on. Later calls do nothing.
#[cfg(not(windows))]
pub(crate) fn watch() {}

/// Watch for the end of the session from now on. Later calls do nothing.
#[cfg(windows)]
pub(crate) fn watch() {
    static WATCH: std::sync::Once = std::sync::Once::new();
    WATCH.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("session-end".into())
            .spawn(|| {
                if let Err(e) = windows_end::run() {
                    log::warn!("the end of the Windows session is not watched: {e}");
                }
            });
        if let Err(e) = spawned {
            log::warn!("the end of the Windows session is not watched: {e}");
        }
    });
}

#[cfg(windows)]
mod windows_end {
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
    /// everything that does not ask, a core among it, has 0x280.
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
