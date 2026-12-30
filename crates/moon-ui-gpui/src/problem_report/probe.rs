//! Run this test alone with --exact and MOON_REPORT_PNG naming a fresh PNG.
//! MOON_REPORT_CASE selects covered, offscreen, minimized, or a zero-based display index.
//! MOON_REPORT_SIZE selects a large physical client for timing the complete worker read.

use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use anyhow::{Context as _, ensure};
use gpui::{
    AppContext as _, Bounds, Context, GpuCanvasDrawContext, GpuCanvasDriver, GpuCanvasTextContext,
    GpuFrameDecision, GpuFrameInfo, IntoElement, ParentElement as _, Render, Styled as _, Window,
    WindowBounds, div, font, gpu_canvas, point, px, rgb, size,
};
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::DwmFlush,
            Gdi::{
                ClientToScreen, CreateSolidBrush, DeleteObject, FillRect, GetDC, ReleaseDC,
                UpdateWindow,
            },
        },
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

use super::frame;
use crate::panels::chart::shot::win::own::capture_own_window;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};

const ARMED: u32 = 0x95ab_32e1;
static PRINTS: AtomicUsize = AtomicUsize::new(0);
static MESSAGES: AtomicUsize = AtomicUsize::new(0);

/// Count print requests and allow a 4K client on a smaller desktop in this test only.
pub(super) unsafe extern "system" fn observe(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    MESSAGES.fetch_add(1, Ordering::Relaxed);
    if matches!(msg, WM_PRINT | WM_PRINTCLIENT) {
        PRINTS.fetch_add(1, Ordering::Relaxed);
    }
    let result = unsafe { DefSubclassProc(hwnd, msg, w, l) };
    if msg == WM_GETMINMAXINFO && std::env::var_os("MOON_REPORT_SIZE").is_some() {
        // SAFETY: this synchronous message lends a writable MINMAXINFO until we return.
        let limits = unsafe { &mut *(l.0 as *mut MINMAXINFO) };
        limits.ptMaxTrackSize.x = limits.ptMaxTrackSize.x.max(4096);
        limits.ptMaxTrackSize.y = limits.ptMaxTrackSize.y.max(2304);
    }
    result
}

/// Draw saturated blue and yellow through the two distinct GPU passes.
struct Surface;

impl GpuCanvasDriver for Surface {
    /// Submit the scene independently of focus.
    fn frame(&mut self, _: GpuFrameInfo) -> GpuFrameDecision {
        GpuFrameDecision::RequestPresent
    }

    /// The canvas text is submitted after draw, just like chart labels.
    fn prepare_text(&mut self, ctx: &mut GpuCanvasTextContext<'_>) -> anyhow::Result<()> {
        ctx.draw_text(
            point(px(16.), px(65.)),
            "CANVAS",
            font("Arial"),
            px(20.),
            px(28.),
            rgb(0xffff00).into(),
        )?;
        Ok(())
    }

    /// Clear the full underlay to a colour no other element uses.
    fn draw(&mut self, ctx: &mut GpuCanvasDrawContext<'_>) -> anyhow::Result<()> {
        let (_, context, target) =
            crate::chartdx::gpu::borrow_d3d(&ctx.gpu).context("D3D11 required")?;
        unsafe { context.ClearRenderTargetView(&target, &[0., 0., 1., 1.]) };
        Ok(())
    }
}

/// A first unarmed frame lets the check distinguish stale output.
struct Host(bool);

impl Render for Host {
    /// Green identifies GPUI text independently of the yellow canvas text.
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .child(gpu_canvas(Surface).absolute().inset_0().size_full())
            .child(
                div()
                    .absolute()
                    .left(px(16.))
                    .top(px(24.))
                    .text_size(px(20.))
                    .text_color(rgb(0x00ff00))
                    .child("GPUI"),
            )
            .children(self.0.then(|| frame::stamp(ARMED, window.scale_factor())))
    }
}

/// A foreign-thread magenta occluder, destroyed on its creating thread on every return.
struct Cover(HWND);

impl Drop for Cover {
    /// Release the temporary native window even on an assertion failure.
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// Cover the text without activating either window.
fn cover(hwnd: HWND) -> anyhow::Result<Cover> {
    let mut origin = POINT { x: 4, y: 4 };
    unsafe {
        ClientToScreen(hwnd, &mut origin).ok()?;
        // WindowFromPoint skips STATIC controls, making them unsuitable for proving occlusion.
        let cover = Cover(CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("BUTTON"),
            w!(""),
            WS_POPUP,
            origin.x,
            origin.y,
            210,
            170,
            None,
            None,
            None,
            None,
        )?);
        SetWindowPos(
            cover.0,
            Some(HWND_TOPMOST),
            origin.x,
            origin.y,
            210,
            170,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )?;
        UpdateWindow(cover.0).ok()?;
        let dc = GetDC(Some(cover.0));
        let brush = CreateSolidBrush(COLORREF(0xff00ff));
        let painted = FillRect(
            dc,
            &RECT {
                left: 0,
                top: 0,
                right: 210,
                bottom: 170,
            },
            brush,
        );
        ReleaseDC(Some(cover.0), dc);
        DeleteObject(brush.into()).ok()?;
        ensure!(painted != 0, "cover not painted");
        DwmFlush()?;
        eprintln!("cover at {}, {}", origin.x, origin.y);
        ensure!(
            WindowFromPoint(POINT {
                x: origin.x + 150,
                y: origin.y + 50
            }) == cover.0,
            "cover not above target"
        );
        Ok(cover)
    }
}

/// Time the report path separately from saving diagnostic pixels and checking both GPU passes.
fn measure(handle: isize, scale: f32, minimized: bool, path: PathBuf) -> anyhow::Result<()> {
    let hwnd = HWND(handle as *mut _);
    let mut rect = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rect)? };
    let _cover = if minimized { None } else { Some(cover(hwnd)?) };
    ensure!(
        unsafe { IsIconic(hwnd) }.as_bool() == minimized,
        "wrong window state"
    );
    if std::env::var_os("MOON_REPORT_SIZE").is_some() {
        unsafe { DwmFlush()? };
        let start = Instant::now();
        let result = super::capture::Job::start(start)
            .expect("one worker")
            .picture(handle, scale, &super::covers::FrameNumbers::stamped(ARMED))
            .ok();
        let acquired = start.elapsed();
        let converted = Instant::now();
        let result = result.and_then(|raw| raw.finish());
        eprintln!("acquired={acquired:?} conversion={:?}", converted.elapsed());
        eprintln!(
            "picture {}x{} at {scale}: {} us accepted={}",
            rect.right,
            rect.bottom,
            start.elapsed().as_micros(),
            result.is_some()
        );
    }
    let messages = MESSAGES.load(Ordering::Relaxed);
    let prints = PRINTS.load(Ordering::Relaxed);
    let started = Instant::now();
    let result = capture_own_window(hwnd);
    eprintln!(
        "capture {} us, messages {}, print requests {}, client {}x{}, scale {scale}, DPI {}",
        started.elapsed().as_micros(),
        MESSAGES.load(Ordering::Relaxed) - messages,
        PRINTS.load(Ordering::Relaxed) - prints,
        rect.right,
        rect.bottom,
        unsafe { GetDpiForWindow(hwnd) }
    );
    if minimized {
        ensure!(result.is_err(), "stale minimized picture");
        return Ok(());
    }
    let (obtained, dib) = result?;
    eprintln!(
        "native pixels obtained after {} us",
        obtained.duration_since(started).as_micros()
    );
    let mut image = image::RgbImage::from_raw(dib.width, dib.height, dib.to_rgb_top_down())
        .context("bad DIB")?;
    image.save(path)?;
    ensure!(
        (dib.width, dib.height) == (rect.right as u32, rect.bottom as u32),
        "client size mismatch"
    );
    let count = |rgb| image.pixels().filter(|p| p.0 == rgb).count();
    let (blue, green, yellow, magenta) = (
        count([0, 0, 255]),
        count([0, 255, 0]),
        count([255, 255, 0]),
        count([255, 0, 255]),
    );
    let stamp = frame::read_and_erase(&mut image, scale);
    eprintln!("blue={blue} GPUI={green} canvas_text={yellow} cover={magenta} frame={stamp:?}");
    ensure!(magenta == 0, "occluder leaked");
    ensure!(
        blue > 500 && green > 5 && yellow > 5,
        "missing GPU pass or text"
    );
    ensure!(stamp == Some(ARMED), "wrong frame");
    Ok(())
}

/// Detect capture regressions on a real DirectComposition surface in an isolated test process.
#[test]
#[ignore = "requires an interactive Windows desktop and a fresh output path"]
fn synthetic_window() {
    assert!(std::env::args().any(|arg| arg == "--exact"));
    let path = PathBuf::from(std::env::var_os("MOON_REPORT_PNG").expect("output PNG"));
    assert!(!path.exists());
    let case = std::env::var("MOON_REPORT_CASE").unwrap_or_else(|_| "covered".into());
    let minimized = case == "minimized";
    std::thread::spawn(|| {
        std::thread::park_timeout(Duration::from_secs(30));
        eprintln!("probe timeout");
        std::process::exit(2);
    });
    gpui_platform::application().run(move |app| {
        let displays = app.displays();
        eprintln!("displays={}", displays.len());
        let display = if case == "offscreen" {
            displays
                .iter()
                .find(|display| {
                    let mut info = MONITORINFO {
                        cbSize: size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    let monitor = HMONITOR(u64::from(display.id()) as *mut _);
                    unsafe {
                        GetMonitorInfoW(monitor, &mut info).as_bool()
                            && info.rcMonitor.left == GetSystemMetrics(SM_XVIRTUALSCREEN)
                    }
                })
                .expect("leftmost screen")
                .clone()
        } else {
            case.parse::<usize>()
                .map(|index| displays[index].clone())
                .unwrap_or_else(|_| app.primary_display().expect("display"))
        };
        let bounds = Bounds::new(
            display.bounds().origin + point(px(48.), px(48.)),
            size(px(220.), px(140.)),
        );
        let mut options = crate::window::windowing::detached_panel_window_options(
            "Capture",
            WindowBounds::Windowed(bounds),
            Some(display.id()),
            None,
        );
        options.show = false;
        options.focus = false;
        app.open_window(options, move |window, app| {
            let RawWindowHandle::Win32(native) = window.window_handle().expect("handle").as_raw()
            else {
                panic!("Win32 required")
            };
            let handle = native.hwnd.get();
            let hwnd = HWND(handle as *mut _);
            unsafe {
                let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                assert_ne!(style & WS_EX_NOREDIRECTIONBITMAP.0 as isize, 0);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE.0 as isize);
                assert_ne!(
                    GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_NOACTIVATE.0 as isize,
                    0
                );
                SetWindowSubclass(hwnd, Some(observe), 1, 0)
                    .ok()
                    .expect("subclass");
                let mut pos = RECT::default();
                GetWindowRect(hwnd, &mut pos).expect("position");
                let x = if case == "offscreen" {
                    GetSystemMetrics(SM_XVIRTUALSCREEN) - 64
                } else {
                    pos.left
                };
                let (width, height) = match std::env::var("MOON_REPORT_SIZE").as_deref() {
                    Ok("1440") => (2560, 1440),
                    Ok("2160") => (3840, 2160),
                    Err(_) => (440, 290),
                    _ => panic!("expected 1440 or 2160"),
                };
                SetWindowPos(
                    hwnd,
                    Some(HWND_TOP),
                    x,
                    pos.top,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
                .expect("show");
                if std::env::var_os("MOON_REPORT_SIZE").is_some() {
                    // SetWindowPos includes the invisible resize margins. Measure them on
                    // the target monitor instead of assuming a particular frame or DPI.
                    let mut client = RECT::default();
                    GetClientRect(hwnd, &mut client).expect("client");
                    GetWindowRect(hwnd, &mut pos).expect("frame");
                    SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        width + (pos.right - pos.left - client.right),
                        height + (pos.bottom - pos.top - client.bottom),
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
                    )
                    .expect("size client");
                    GetClientRect(hwnd, &mut client).expect("resized client");
                    assert_eq!((client.right, client.bottom), (width, height));
                }
            }
            let host = app.new(|_| Host(false));
            let armed = host.clone();
            window.on_next_frame(move |window, app| {
                armed.update(app, |view, cx| {
                    view.0 = true;
                    cx.notify();
                });
                window.refresh();
                window.on_next_frame(move |window, app| {
                    let scale = window.scale_factor();
                    if minimized {
                        let _ = unsafe { ShowWindow(hwnd, SW_SHOWMINNOACTIVE) };
                    }
                    app.background_spawn(async move {
                        if let Err(error) = measure(handle, scale, minimized, path) {
                            eprintln!("probe failed: {error:#}");
                            std::process::exit(1);
                        }
                        eprintln!("probe passed");
                        std::process::exit(0);
                    })
                    .detach();
                });
            });
            host
        })
        .expect("open synthetic host");
    });
}
