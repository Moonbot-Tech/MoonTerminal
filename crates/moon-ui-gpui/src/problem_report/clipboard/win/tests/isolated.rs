//! Exercise the native file transfer in a dedicated process with its own noninteractive clipboard.

use super::super::*;
use crate::problem_report::window::tests::pending_press;
use std::{ffi::c_void, fs, mem::size_of_val, ptr::null};
use windows::{
    Win32::{
        Foundation::GENERIC_ALL,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
            WS_POPUP, WSF_VISIBLE,
        },
    },
    core::w,
};

// These test-only calls would otherwise add desktop and security features to the application.
#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowStationW(
        name: *const u16,
        flags: u32,
        access: u32,
        attributes: *const c_void,
    ) -> isize;
    fn SetProcessWindowStation(station: isize) -> i32;
    fn GetProcessWindowStation() -> isize;
    fn GetUserObjectInformationW(
        object: isize,
        index: i32,
        info: *mut c_void,
        len: u32,
        needed: *mut u32,
    ) -> i32;
    fn CreateDesktopW(
        name: *const u16,
        device: *const u16,
        mode: *const c_void,
        flags: u32,
        access: u32,
        attributes: *const c_void,
    ) -> isize;
    fn SetThreadDesktop(desktop: isize) -> i32;
    fn GetThreadDesktop(thread: u32) -> isize;
}

/// Both the hidden owner and the worker must be on the new desktop before any clipboard call.
fn join_desktop(station: isize, desktop: isize) {
    // SAFETY: the isolated process holds both handles through the end of the test.
    unsafe {
        assert_eq!(GetProcessWindowStation(), station);
        assert_ne!(SetThreadDesktop(desktop), 0);
        assert_eq!(GetThreadDesktop(GetCurrentThreadId()), desktop);
    }
}

/// Validate the actual station name before permitting a clipboard operation.
fn station_name(station: isize) -> String {
    const UOI_NAME: i32 = 2;
    let mut name = [0u16; 256];
    let mut needed = 0;
    // SAFETY: the buffer size is supplied in bytes, and the handle belongs to this process.
    unsafe {
        assert_ne!(
            GetUserObjectInformationW(
                station,
                UOI_NAME,
                name.as_mut_ptr().cast(),
                size_of_val(&name) as u32,
                &mut needed
            ),
            0,
            "cannot identify the window station"
        );
    }
    let end = name
        .iter()
        .position(|&v| v == 0)
        .expect("unterminated station name");
    assert_ne!(end, 0, "empty station name");
    String::from_utf16(&name[..end]).expect("invalid station name")
}

/// A null name selects the logon session's noninteractive station without administrator rights.
fn private_desktop() -> (isize, isize) {
    const UOI_FLAGS: i32 = 1;
    // SAFETY: the process owns these handles until exit. No existing desktop is shown.
    unsafe {
        let initial = station_name(GetProcessWindowStation());
        let station = CreateWindowStationW(null(), 0, GENERIC_ALL.0, null());
        assert_ne!(station, 0, "{}", std::io::Error::last_os_error());
        assert_ne!(SetProcessWindowStation(station), 0);
        let mut flags = [0i32; 3];
        let mut needed = 0;
        assert_ne!(
            GetUserObjectInformationW(
                station,
                UOI_FLAGS,
                flags.as_mut_ptr().cast(),
                size_of_val(&flags) as u32,
                &mut needed
            ),
            0
        );
        assert_eq!(flags[2] & WSF_VISIBLE, 0, "station is interactive");
        let actual = station_name(station);
        assert!(
            !actual.eq_ignore_ascii_case("WinSta0"),
            "interactive station name"
        );
        assert!(
            !actual.eq_ignore_ascii_case(&initial),
            "still on the original station"
        );
        let desktop_name: Vec<_> = format!("report-only-{}\0", std::process::id())
            .encode_utf16()
            .collect();
        let desktop = CreateDesktopW(
            desktop_name.as_ptr(),
            null(),
            null(),
            0,
            GENERIC_ALL.0,
            null(),
        );
        assert_ne!(desktop, 0, "{}", std::io::Error::last_os_error());
        join_desktop(station, desktop);
        (station, desktop)
    }
}

/// Use the shell's parser on the published handle, independently of our encoder.
fn read_files(expected: &[&Path]) {
    // SAFETY: the borrowed drop handle stays valid until the guard closes the clipboard.
    unsafe {
        OpenClipboard(None).expect("open private clipboard");
        let guard = ClipboardGuard;
        let drop = HDROP(GetClipboardData(CF_HDROP.0.into()).expect("file list").0);
        assert_eq!(DragQueryFileW(drop, u32::MAX, None), expected.len() as u32);
        for (i, path) in expected.iter().enumerate() {
            let len = DragQueryFileW(drop, i as u32, None);
            let mut file = vec![0u16; len as usize + 1];
            assert_eq!(DragQueryFileW(drop, i as u32, Some(&mut file)), len);
            let decoded = String::from_utf16(&file[..len as usize]).expect("UTF-16");
            assert_eq!(Path::new(&decoded), *path);
            assert!(Path::new(&decoded).is_file());
        }
        guard.close().expect("close private clipboard");
    }
}

/// Without a receipt the entire list must belong to this installation before a press can clear it.
fn restarted_press(handle: isize, foreign: &[&Path]) {
    let reports = moon_core::config::paths::reports_dir();
    let folder = reports.join("7");
    let picture = folder.join("Окно 1.png");
    let text = folder.join("Report.txt");
    let sibling = reports.with_file_name("reports-old").join("Report.txt");
    let valid = AtomicBool::new(true);
    for paths in [
        foreign,
        &[picture.as_path(), foreign[1]],
        &[foreign[0], text.as_path()],
        &[sibling.as_path()],
        &[folder.join("../../outside.txt").as_path()],
    ] {
        let other = copy(handle, paths, &valid).unwrap();
        assert!(pending_press(None, false, None));
        assert!(still_ours(other), "foreign list lost: {paths:?}");
    }

    let data = stage(&[b"A\0\0\0"]).unwrap();
    // SAFETY: this worker and its owner window share the private desktop.
    unsafe {
        OpenClipboard(Some(HWND(handle as *mut _))).unwrap();
        let guard = ClipboardGuard;
        EmptyClipboard().unwrap();
        hand_over(data, windows::Win32::System::Ole::CF_UNICODETEXT.0.into()).unwrap();
        guard.close().unwrap();
    }
    let plain = unsafe { GetClipboardSequenceNumber() };
    assert!(pending_press(None, false, None));
    assert!(still_ours(plain), "plain text lost");

    let old = copy(handle, &[&picture, &text], &valid).unwrap();
    // A delayed inspection must not retire a newer report, even in the same folder.
    assert!(clear_if_ours(plain, Some(&reports)));
    assert!(still_ours(old));
    assert!(pending_press(None, false, None));
    assert!(!still_ours(old), "previous run still available for paste");
    // SAFETY: this worker is still on the private desktop.
    unsafe {
        OpenClipboard(None).unwrap();
        let guard = ClipboardGuard;
        assert!(GetClipboardData(CF_HDROP.0.into()).is_err());
        guard.close().unwrap();
    }

    // The executable path can have different casing after a restart.
    let previous = reports.with_file_name("REPORTS").join("7/Report.txt");
    let old = copy(handle, &[&previous], &valid).unwrap();
    assert!(pending_press(None, false, None));
    assert!(!still_ours(old), "same installation with different casing");
}

/// Exercise both a running terminal and a restart. Process exit releases the station.
#[test]
#[ignore = "requires a separate process with its own Win32 window station"]
fn private_file_list() {
    assert!(std::env::args().any(|a| a == "--exact"));
    let (station, desktop) = private_desktop();
    let dir = std::env::temp_dir().join(format!("report-test-{}", std::process::id()));
    fs::create_dir(&dir).expect("fresh directory");
    assert!(moon_core::config::paths::set_data_dir_override(dir.clone()));
    let picture = dir.join("Окно 1.png");
    let text = dir.join("Report.txt");
    image::RgbImage::new(1, 1).save(&picture).expect("PNG");
    fs::write(&text, "Report").expect("text file");
    // SAFETY: the built-in static control is hidden and belongs to this test thread.
    let window = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("Report"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            None,
            None,
        )
    }
    .expect("clipboard owner");
    let handle = window.0 as isize;
    std::thread::scope(|scope| {
        let paths = [picture.as_path(), text.as_path()];
        let worker = std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn_scoped(scope, move || {
                join_desktop(station, desktop);
                let receipt = copy(handle, &paths, &AtomicBool::new(true)).expect("native publish");
                assert!(still_ours(receipt));
                read_files(&paths);
                let released = pending_press(Some(receipt), false, None);
                assert!(
                    !still_ours(receipt),
                    "new copy still offers the previous report"
                );
                // SAFETY: this worker is attached to the private desktop.
                unsafe {
                    OpenClipboard(None).expect("open cleared clipboard");
                    let guard = ClipboardGuard;
                    assert!(GetClipboardData(CF_HDROP.0.into()).is_err());
                    guard.close().unwrap();
                }
                assert!(released, "retired report still pinned");
                let other = copy(handle, &paths[1..], &AtomicBool::new(true)).unwrap();
                assert!(pending_press(Some(receipt), false, None));
                assert!(still_ours(other));
                assert!(clear_if_ours(receipt, None));
                read_files(&paths[1..]);
                assert!(
                    pending_press(Some(other), true, None),
                    "save failure kept old files"
                );
                assert!(!still_ours(other));
                let busy = copy(handle, &paths, &AtomicBool::new(true)).unwrap();
                std::thread::scope(|scope| {
                    let (send, receive) = std::sync::mpsc::sync_channel(0);
                    let (signal, events) = std::sync::mpsc::sync_channel(0);
                    scope.spawn(move || {
                        join_desktop(station, desktop);
                        // Use the fixture HWND so the clear's null owner cannot reopen it.
                        // SAFETY: the owner stays alive until both workers exit.
                        unsafe { OpenClipboard(Some(HWND(handle as *mut _))) }.unwrap();
                        let guard = ClipboardGuard;
                        signal.send(()).unwrap();
                        receive.recv().unwrap();
                        guard.close().unwrap();
                        signal.send(()).unwrap();
                    });
                    events.recv().unwrap();
                    assert!(still_ours(busy));
                    // SAFETY: only the fixture clipboard is reachable from this thread.
                    assert!(
                        unsafe { OpenClipboard(None) }.is_err(),
                        "clipboard was not locked"
                    );
                    assert!(pending_press(
                        Some(busy),
                        false,
                        Some(&|| {
                            send.send(()).unwrap();
                            events.recv().unwrap();
                        })
                    ));
                });
                assert!(!still_ours(busy));
                restarted_press(handle, &paths);
            })
            .unwrap();
        // The worker may send a synchronous message to the owner during publication.
        let mut msg = MSG::default();
        while !worker.is_finished() {
            // SAFETY: the test process runs only this window on the private desktop.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        worker.join().expect("clipboard worker");
    });
    // SAFETY: the worker is done and this is still the window's creating thread.
    unsafe { DestroyWindow(window) }.expect("remove owner");
    for file in [picture, text] {
        fs::remove_file(file).expect("remove fixture");
    }
    fs::remove_dir(dir).expect("remove fixture directory");
}
