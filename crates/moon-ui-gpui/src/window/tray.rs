//! The terminal's icon in the notification area ("system tray"), which keeps a core on this
//! computer in sight while the terminal's windows are closed.
//!
//! The icon is there whenever the settings lead to a core installed on this computer
//! (`backend::local_core`), and nowhere else: macOS, a bench and a terminal with no such core show
//! none. Its hover text names each core with what it does, in the words of the core's card; its
//! menu opens the terminal, starts or stops each core, and quits. A click on it opens the terminal,
//! and so does a start or a stop: a stop is asked about as the card asks, and a start that fails is
//! told in a main window.
//!
//! Closing the terminal — its last main window, or the close the connect wizard asks for — leaves
//! it in the tray instead of quitting when a core that lives without the terminal is up and the
//! desktop really shows the icon ([`takes_over`]). Every window closes then, the way a Settings
//! rebuild closes them, and the application stays (`QuitMode::Explicit`) with its sessions; the
//! icon, "Open" or a second launch opens the main windows again where they were ([`show`]). Nothing
//! is stopped or asked on the way into the tray: the terminal has not quit. "Quit" is the
//! terminal's own quit (`quit_confirm::quit`): the cores that stop with the terminal stop, an open
//! position on them is asked about in a main window opened for that, and the others run on as
//! services. In every other case the close quits exactly as it does without the tray.
//!
//! What it shows changes only when a core's state does. The terminal's own changes of its cores and
//! of the rows that lead to them move `LocalCores::revision`, which a backend notify brings here,
//! and the system is asked about them at once; the system's own (a crash, a
//! stop from the system's tools) are read every [`LOOK`] off the main thread while a core is
//! installed, and not at all otherwise; so is whether each starts with the computer, which the
//! system's tools may change too (`Backend::local_cores_reread`). The icon goes to the platform only when it differs from the
//! one shown, and nothing here notifies a view: the tray never draws a frame.

#[cfg(test)]
mod tests;

use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Entity, Global, QuitMode, TrayIcon,
    TrayIconEvent, TrayIconImage, TrayMenuItem,
};
use moon_core::local_core::State;
use rust_i18n::t;

use crate::Backend;
use crate::backend::local_core::{LocalAct, LocalShown, look};
use crate::settings::connections::LocalCard;
use crate::window::{detached, group_window, windowing};

/// How often the system is asked what the cores do while one is installed: one may end, or be
/// started or stopped, without the terminal.
const LOOK: Duration = Duration::from_secs(5);
/// The menu line that opens the terminal.
const OPEN: &str = "open";
/// The menu line that quits it.
const QUIT: &str = "quit";

/// The tray of this run, set up by [`install`]. A run without it has no tray at all.
#[derive(Default)]
struct Tray {
    /// The cores the icon shows, with what the system last said of each.
    cores: Vec<TrayCore>,
    /// What the platform was last given; `None` while there is no icon.
    shown: Option<TrayIcon>,
    /// The terminal's own picture, decoded once.
    image: Option<TrayIconImage>,
    /// `LocalCores::revision` the cores were last read at.
    revision: u64,
    /// The system is being asked every [`LOOK`].
    watching: bool,
    /// Every window is closed and the terminal lives in the tray.
    hidden: bool,
    /// The Profit Monitor was open when the windows closed into the tray: [`show`] reopens it.
    monitor: bool,
}

impl Global for Tray {}

/// A core on this computer as the tray knows it.
struct TrayCore {
    local: LocalShown,
    /// What the system last said of it; `None` until it was first asked.
    seen: Option<Result<State, String>>,
}

impl TrayCore {
    /// The core as its card in Settings would show it: the same words for what it does, and the
    /// same one thing that can be done with it.
    fn card(&self) -> LocalCard {
        LocalCard {
            seen: self.seen.clone(),
            busy: self.local.busy,
            stops: !self.local.lives_on,
        }
    }
}

/// Set up the tray, once at startup, in a run that has cores on this computer to start and stop:
/// the icon follows them from here on.
pub(crate) fn install(backend: &Entity<Backend>, cx: &mut App) {
    let image = windowing::group_icon_png(0).and_then(|png| {
        TrayIconImage::from_bytes(png)
            .inspect_err(|e| log::warn!("tray: the terminal's picture does not decode: {e:#}"))
            .ok()
    });
    cx.set_global(Tray {
        image,
        ..Tray::default()
    });
    let events = backend.clone();
    cx.on_tray_icon_event(move |event, cx| on_event(&events, event, cx))
        .detach();
    // The terminal's own changes of its cores: a start or a stop, the setting, an install, a removal.
    cx.observe(backend, |backend, cx| {
        let revision = backend.read(cx).local_cores.revision;
        if cx.global::<Tray>().revision != revision {
            refresh(&backend, cx);
        }
    })
    .detach();
    refresh(backend, cx);
}

/// Read the cores from the backend again, keep what the system said of each, and show the icon
/// they make. While one is installed, the system is asked too.
fn refresh(backend: &Entity<Backend>, cx: &mut App) {
    let (revision, installed, now) = {
        let b = backend.read(cx);
        (
            b.local_cores.revision,
            b.local_cores_installed(),
            b.local_cores_shown(),
        )
    };
    let tray = cx.global_mut::<Tray>();
    tray.revision = revision;
    let mut before = std::mem::take(&mut tray.cores);
    tray.cores = now
        .into_iter()
        .map(|local| {
            let seen = before
                .iter_mut()
                .find(|known| known.local.core.dir() == local.core.dir())
                .and_then(|known| known.seen.take());
            TrayCore { local, seen }
        })
        .collect();
    let start_watch = installed && !tray.watching;
    show_icon(cx);
    if start_watch {
        watch(backend.clone(), cx);
    } else if installed {
        // Something was just done with a core, or its rows changed: what the system says of it now
        // counts at once, not at the next look, for the icon and for a close that follows.
        cx.spawn(async move |cx| look_at(cx).await).detach();
    }
}

/// Ask the system what the cores do, now and every [`LOOK`], for as long as one is installed.
fn watch(backend: Entity<Backend>, cx: &mut App) {
    cx.global_mut::<Tray>().watching = true;
    cx.spawn(async move |cx| {
        loop {
            let installed = cx.update(|cx| {
                let installed = backend.read(cx).local_cores_installed();
                if !installed {
                    cx.global_mut::<Tray>().watching = false;
                }
                installed
            });
            if !installed {
                return;
            }
            look_at(cx).await;
            // Whether each lives on after the close may change outside the terminal too.
            Backend::local_cores_reread(&backend, cx).await;
            cx.background_executor().timer(LOOK).await;
        }
    })
    .detach();
}

/// Ask the system off the main thread what the cores the tray shows do, and keep the answers. When
/// the cores change meanwhile the answers are dropped: they may predate the change, and the look
/// begun after it is the one that counts.
async fn look_at(cx: &mut AsyncApp) {
    let (revision, cores) = cx.update(|cx| {
        let tray = cx.global::<Tray>();
        let cores = tray.cores.iter().map(|known| known.local.core.clone());
        (tray.revision, cores.collect::<Vec<_>>())
    });
    if cores.is_empty() {
        return;
    }
    let seen = cx
        .background_spawn(async move {
            cores
                .into_iter()
                .map(|core| {
                    let seen = look(&core);
                    (core, seen)
                })
                .collect::<Vec<_>>()
        })
        .await;
    cx.update(|cx| {
        let tray = cx.global_mut::<Tray>();
        if tray.revision != revision {
            return;
        }
        for (core, seen) in seen {
            let known = tray.cores.iter_mut();
            if let Some(known) = known.into_iter().find(|k| k.local.core.dir() == core.dir()) {
                known.seen = Some(seen);
            }
        }
        show_icon(cx);
    });
}

/// Give the platform the icon the cores make now, when it differs from the one it shows. No core,
/// no icon.
fn show_icon(cx: &mut App) {
    let tray = cx.global_mut::<Tray>();
    let icon = (!tray.cores.is_empty()).then(|| icon(&tray.cores, tray.image.as_ref()));
    if icon == tray.shown {
        return;
    }
    tray.shown = icon.clone();
    if let Err(e) = cx.set_tray_icon(icon) {
        log::warn!("tray: the icon is not shown: {e:#}");
    }
}

/// The icon for `cores`: the hover text says what each does, and the menu offers what can be done
/// with it now. One that something is being done with, or that the system cannot tell of, is a
/// greyed line saying so.
fn icon(cores: &[TrayCore], image: Option<&TrayIconImage>) -> TrayIcon {
    let mut tooltip = String::from("MoonTerminal");
    let mut menu = vec![
        TrayMenuItem::action(OPEN, t!("local_core.tray.open").to_string()),
        TrayMenuItem::separator(),
    ];
    for core in cores {
        let (uid, name) = (core.local.uid, core.local.name.as_str());
        let card = core.card();
        let (state, _) = card.status();
        tooltip.push_str(&format!("\n{name}: {state}"));
        menu.push(match card.offers() {
            Some(LocalAct::Start) => TrayMenuItem::action(
                menu_id(LocalAct::Start, uid),
                t!("local_core.tray.start", name = name).to_string(),
            ),
            Some(_) => TrayMenuItem::action(
                menu_id(LocalAct::Stop, uid),
                t!("local_core.tray.stop", name = name).to_string(),
            ),
            None => TrayMenuItem::action(format!("state:{uid}"), format!("{name}: {state}"))
                .disabled(true),
        });
    }
    menu.push(TrayMenuItem::separator());
    menu.push(TrayMenuItem::action(
        QUIT,
        t!("local_core.tray.quit").to_string(),
    ));
    let icon = TrayIcon::new(tooltip).menu(menu);
    match image {
        Some(image) => icon.image(image.clone()),
        None => icon,
    }
}

/// The id of the menu line that does `act`, a start or a stop, with the core of row `uid`.
fn menu_id(act: LocalAct, uid: u64) -> String {
    match act {
        LocalAct::Start => format!("start:{uid}"),
        _ => format!("stop:{uid}"),
    }
}

/// What the menu line `id` does with which row's core, when it is a start or a stop.
fn parse(id: &str) -> Option<(LocalAct, u64)> {
    let (act, uid) = id.split_once(':')?;
    let act = match act {
        "start" => LocalAct::Start,
        "stop" => LocalAct::Stop,
        _ => return None,
    };
    Some((act, uid.parse().ok()?))
}

/// Answer a click on the icon or a pick from its menu.
fn on_event(backend: &Entity<Backend>, event: &TrayIconEvent, cx: &mut App) {
    match event {
        TrayIconEvent::Click | TrayIconEvent::DoubleClick => show(backend, cx),
        TrayIconEvent::MenuItem(id) => match id.as_ref() {
            OPEN => show(backend, cx),
            QUIT => quit(backend, cx),
            id => match parse(id) {
                Some((LocalAct::Stop, uid)) => ask_stop(backend, uid, cx),
                Some((act, uid)) => start(backend, uid, act, cx),
                None => log::warn!("tray: unknown menu line {id:?}"),
            },
        },
    }
}

/// Start the core of row `uid` (`act`). The terminal opens for it: a start that fails is told in a
/// main window, and with none open the reason would reach nobody.
fn start(backend: &Entity<Backend>, uid: u64, act: LocalAct, cx: &mut App) {
    show(backend, cx);
    let Some(main) = backend.read(cx).group_windows.values().next().copied() else {
        return;
    };
    backend.update(cx, |b, cx| b.local_core_act(uid, act, main.into(), cx));
}

/// Stop the core of row `uid` after the question its card asks, in a main window: the terminal
/// opens for it. A core is not stopped from a menu line alone, whatever it holds.
fn ask_stop(backend: &Entity<Backend>, uid: u64, cx: &mut App) {
    show(backend, cx);
    let Some(main) = backend.read(cx).group_windows.values().next().copied() else {
        return;
    };
    let backend = backend.clone();
    // Through the window, not its root view: the question opens a dialog on that root, which must
    // not be leased already.
    let _ = AnyWindowHandle::from(main).update(cx, |_, window, cx| {
        // The menu offers a stop only for a core that runs.
        crate::settings::connections::ask_stop(backend, uid, false, window, cx);
    });
}

/// Quit the terminal as its own close does. With its windows closed, the cores that stop with it
/// need a main window to ask about their positions in and to wait in, so it opens first.
fn quit(backend: &Entity<Backend>, cx: &mut App) {
    if hidden(cx) && backend.read(cx).local_cores_any() {
        show(backend, cx);
    }
    crate::window::quit_confirm::quit(backend.clone(), cx);
}

/// Whether the terminal lives in the tray, every window closed.
fn hidden(cx: &App) -> bool {
    cx.try_global::<Tray>().is_some_and(|tray| tray.hidden)
}

/// Bring the terminal to the front: open its main windows where they were when it lives in the
/// tray, or raise the ones open. A second launch of the terminal comes here too.
pub(crate) fn show(backend: &Entity<Backend>, cx: &mut App) {
    if !hidden(cx) {
        let open: Vec<_> = backend.read(cx).group_windows.values().copied().collect();
        for handle in open {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
        return;
    }
    log::info!("tray: the terminal opens again");
    let tray = cx.global_mut::<Tray>();
    tray.hidden = false;
    let monitor = std::mem::take(&mut tray.monitor);
    // Closing the last window quits again, as it does without the tray.
    cx.set_quit_mode(QuitMode::Default);
    let (cfg, epoch, layout) = {
        let b = backend.read(cx);
        (b.config.clone(), b.epoch, b.layout.clone())
    };
    for (i, group) in group_window::groups(&cfg).into_iter().enumerate() {
        group_window::spawn_group_window(cx, backend, &cfg, group, epoch, &layout, i as f32 * 40.0);
    }
    // The Profit Monitor was open when the terminal went into the tray; it comes back as it does
    // at a launch, behind the main window.
    if monitor {
        crate::analytics::profit_monitor::restore(backend.clone(), cx.active_window(), cx);
    }
    cx.activate(true);
}

/// Whether closing the terminal now leaves it in the tray instead of quitting: a core on this
/// computer that lives without the terminal is up, as far as the system last said, and the desktop
/// shows the icon to come back through. Not while the terminal is quitting or stops its cores.
pub(crate) fn takes_over(backend: &Entity<Backend>, cx: &App) -> bool {
    let Some(tray) = cx.try_global::<Tray>() else {
        return false;
    };
    let b = backend.read(cx);
    if b.quitting || b.local_cores.leaving() || tray.shown.is_none() {
        return false;
    }
    let cores = b.local_cores_shown();
    let seen = |local: &LocalShown| {
        let known = tray.cores.iter();
        let mut known = known.filter(|known| known.local.core.dir() == local.core.dir());
        known.next().and_then(|known| known.seen.as_ref())
    };
    let cores = cores
        .iter()
        .map(|local| (local.lives_on, local.busy, seen(local)));
    runs_on(cores) && cx.is_tray_icon_visible()
}

/// Whether a core that lives without the terminal is up among `cores`, each given as whether it
/// lives on, what is being done with it, and what the system last said of it. One being stopped or
/// removed is down already; one being started is up. Otherwise one not asked about yet, or one the
/// system cannot tell of, counts as up: left running with no icon to show it is what the tray is
/// for.
fn runs_on<'a>(
    cores: impl IntoIterator<Item = (bool, Option<LocalAct>, Option<&'a Result<State, String>>)>,
) -> bool {
    cores.into_iter().any(|(lives_on, busy, seen)| {
        lives_on
            && match busy {
                Some(LocalAct::Stop | LocalAct::Remove) => false,
                Some(LocalAct::Start | LocalAct::Restart) => true,
                None => !matches!(seen, Some(Ok(State::Stopped))),
            }
    })
}

/// Close every window of the terminal and leave it in the tray; [`show`] brings them back. They
/// close the way a Settings rebuild closes them, not the way the quit does: the main windows are
/// taken out of the registry first, so their close quits nothing, and the detached windows are
/// unregistered before they go, so they come back detached rather than docked.
pub(crate) fn hide(backend: &Entity<Backend>, cx: &mut App) {
    log::info!("tray: the terminal closes into the tray, a core on this computer runs on");
    let monitor = backend.read(cx).layout.profit_monitor_open;
    let close = backend.update(cx, |b, cx| {
        // The Profit Monitor's close by hand forgets that it was open, for the next launch too; this
        // close is no such decision. Taken off its handle first, its release leaves the layout be,
        // as it does for a replaced monitor.
        let mut close: Vec<_> = b.profit_monitor_window.take().into_iter().collect();
        // Nobody asked for these tabs and panels back: a repin would dock them and forget that
        // they were detached.
        close.extend(b.detached_chart_windows.drain(..).map(|(_, h)| h));
        b.chart_repin_request.clear();
        close.extend(detached::take_windows(b, |_| true));
        detached::prune_requests(b, |_| true);
        let main: Vec<_> = b.group_windows.values().copied().collect();
        for handle in &main {
            b.close_group_window(handle.window_id(), cx);
        }
        close.extend(main);
        close
    });
    let tray = cx.global_mut::<Tray>();
    tray.hidden = true;
    tray.monitor = monitor;
    // With no window left the application stays; the tray's "Quit" ends it.
    cx.set_quit_mode(QuitMode::Explicit);
    windowing::close_all(close, cx);
    // Settings, Analytics and every other window of the terminal go too. The one being closed by
    // the user, if any, cannot be reached from here and closes by itself.
    for window in cx.windows() {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
}
