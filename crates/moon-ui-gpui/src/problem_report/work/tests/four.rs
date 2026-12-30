//! Four isolated native 1440p clients share one real press and one set deadline.
use super::*;
use crate::{
    problem_report::{covers, probe},
    window::windowing,
};
use gpui::{
    AppContext as _, Bounds, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Window, WindowBounds, div, px, rgb, size,
};
use moon_ui::Root;
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::{Shell::SetWindowSubclass, WindowsAndMessaging::*},
};

/// Only a locked session that kept the unarmed colour may skip the native proof.
static OBSERVED: std::sync::Mutex<(usize, usize)> = std::sync::Mutex::new((0, 0));

/// Observe only known synthetic client pixels in the isolated probe process.
pub(in crate::problem_report) fn observe(dib: &crate::panels::chart::shot::win::DibImage) {
    if std::env::var_os("MOON_REPORT_FOUR_DIR").is_some() {
        let mut counts = OBSERVED.lock().unwrap();
        counts.0 += 1;
        counts.1 += usize::from(dib.pixel(317, 142) == Some([36, 48, 64]));
    }
}

/// A minimal panel exercises registration, paint, coverage and native verification.
struct Panel(Entity<crate::Backend>);

impl Render for Panel {
    /// Real stamp geometry and a nonuniform body, without drawing any private data.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .bg(rgb(if covers::active() { 0x444444 } else { 0x243040 }))
            .child(div().w(px(100.)).h(px(100.)).bg(rgb(0x547068)))
            .children(covers::host_stamp(
                &self.0,
                covers::Host::Panel("Orders"),
                window,
                cx,
            ))
    }
}

/// Only this isolated process has native clients. Normal GPUI test windows have no HWND.
pub(in crate::problem_report::work) fn native_handle(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::Win32(native) = HasWindowHandle::window_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    Some(native.hwnd.get())
}

/// Keep the clients inactive below existing windows, compensating for native resize margins.
pub(super) fn show(window: &Window, width: i32, height: i32) {
    let hwnd = HWND(native_handle(window).expect("native client") as *mut _);
    // SAFETY: this test owns the live HWND and borrows only local, writable rectangles.
    unsafe {
        SetWindowSubclass(hwnd, Some(probe::observe), 1, 0)
            .ok()
            .unwrap();
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE.0 as isize);
        let mut frame = RECT::default();
        let mut client = RECT::default();
        GetWindowRect(hwnd, &mut frame).unwrap();
        GetClientRect(hwnd, &mut client).unwrap();
        SetWindowPos(
            hwnd,
            Some(HWND_BOTTOM),
            0,
            0,
            width + frame.right - frame.left - client.right,
            height + frame.bottom - frame.top - client.bottom,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOMOVE,
        )
        .unwrap();
        GetClientRect(hwnd, &mut client).unwrap();
        assert_eq!((client.right, client.bottom), (width, height));
    }
}

/// Run alone. Each accepted body passed both the acquisition deadline and the painted frame check.
#[test]
#[ignore = "four synthetic nonactivating Windows clients"]
fn four_windows() {
    assert!(std::env::args().any(|a| a == "--exact"));
    assert_eq!(std::env::var("MOON_REPORT_SIZE").as_deref(), Ok("1440"));
    // On Windows GPUI exits the process directly when its event loop stops.
    // The parent verifies an explicit receipt and cleans up after process teardown.
    const DIR: &str = "MOON_REPORT_FOUR_DIR";
    let Some(root) = std::env::var_os(DIR) else {
        let path = std::env::temp_dir().join(format!("report-four-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let name = concat!(module_path!(), "::four_windows")
            .split_once("::")
            .unwrap()
            .1;
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--ignored", "--nocapture"])
            .env(DIR, &path)
            .output()
            .unwrap();
        std::fs::remove_dir_all(path).unwrap();
        let receipt = String::from_utf8_lossy(&result.stderr);
        eprint!("{receipt}");
        if result.status.code() == Some(77) && receipt.contains("SKIPPED locked") {
            std::process::exit(77);
        }
        assert!(
            result.status.success()
                && receipt.contains("1440p offered=4")
                && receipt.contains("checked four clients")
        );
        return;
    };
    assert!(paths::set_data_dir_override(root.into()));
    crate::test_locale::warm();
    gpui_platform::application()
        .with_assets(moon_ui::MoonAssets)
        .run(move |app| {
            moon_ui::init(app);
            covers::observe_layers(app);
            let backend = fixtures::backend(Vec::new(), app);
            let display = app.primary_display().expect("display");
            let bounds = Bounds::new(display.bounds().origin, size(px(500.), px(300.)));
            let mut front = None;
            for i in 0..4 {
                let mut opts = windowing::detached_panel_window_options(
                    "Capture",
                    WindowBounds::Windowed(bounds),
                    Some(display.id()),
                    None,
                );
                opts.show = false;
                opts.focus = false;
                let owner = backend.clone();
                let handle = app
                    .open_window(opts, move |window, cx| {
                        show(window, 2560, 1440);
                        // The native resize happened inside open_window, before GPUI
                        // could deliver WM_SIZE to the new handle. The map and DIB
                        // must describe the same client before we start the clock.
                        window.bounds_changed(cx);
                        let physical = window
                            .viewport_size()
                            .to_device_pixels(window.scale_factor());
                        assert_eq!((physical.width.0, physical.height.0), (2560, 1440));
                        let panel = cx.new(|_| Panel(owner));
                        cx.new(|cx| windowing::frame(Root::new(panel, window, cx).bordered(false)))
                    })
                    .unwrap();
                front = Some(gpui::AnyWindowHandle::from(handle));
                backend.update(app, |b, _| {
                    b.detached_panel_windows
                        .insert((format!("UNIT_{i}"), "Orders".into()), handle);
                });
            }
            let ui = ui::Ui::new(backend.clone(), Default::default(), app);
            app.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let (start, windows) = cx.update(|app| {
                    let started = Instant::now();
                    let windows = ui::inventory(&backend, front, app).0;
                    assert_eq!(windows.first().map(|w| w.handle), front);
                    (started, windows)
                });
                let counts = cx
                    .background_spawn(async move {
                        let shots = shots::capture_all(&ui, windows, start, 0, || {});
                        for shot in &shots {
                            assert_eq!(shot.body.is_some(), shot.offer.picture.is_ok());
                        }
                        let accepted = shots.iter().filter(|s| s.body.is_some()).count();
                        (shots.len(), accepted, start.elapsed())
                    })
                    .await;
                let (offered, accepted, elapsed) = counts;
                eprintln!("1440p offered={offered} accepted={accepted} elapsed={elapsed:?}");
                let (reads, old) = *OBSERVED.lock().unwrap();
                eprintln!("reads={reads} old={old}");
                if offered == 4
                    && accepted == 0
                    && reads > 0
                    && old == reads
                    && std::env::var("MOON_REPORT_LOCKED").as_deref() == Ok("1")
                {
                    eprintln!("SKIPPED locked session retained only unarmed frames");
                    std::process::exit(77);
                }
                if offered != 4 || accepted == 0 {
                    std::process::exit(1);
                }
                eprintln!("checked four clients");
                cx.update(|app| app.quit());
            })
            .detach();
        });
}
