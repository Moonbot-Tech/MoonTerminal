//! Moonbot's library in this process: looked for once, downloaded when its page first needs it, one
//! copy loaded, and the installed one kept current quietly.
//!
//! The library is the process's, not a window's: a download runs on while the page is closed, and
//! the page that is open reads where it stands ([`state`]) and is woken by a timer of its own
//! while that still moves ([`AnalyticsView::watch_engine`]). Everything that touches the disk or
//! the network runs on a thread of this module.

use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_backtest::library::{Build, Download, InstallError, Installer, Library, Update};
use moon_ui::MoonPalette;
use rust_i18n::t;

use super::super::axis::TicksAxis;
use crate::analytics::AnalyticsView;
use crate::design::{self, moon};

#[cfg(test)]
mod tests;

/// How often an installed library is checked for a newer build.
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// How often an open page looks at a library that is still on its way.
const WATCH: Duration = Duration::from_millis(250);

/// Why there is no library, in the words of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::analytics::tuner) enum Trouble {
    /// Moonbot publishes no build for this system: asking again changes nothing.
    Unsupported,
    /// The server was not reached, or the transfer broke off.
    Network,
    /// The server answered with something else than the file.
    Server,
    /// A file is not the one Moonbot signed.
    Damaged,
    /// The system would not load the file.
    Load,
    /// The folder could not be read or written.
    Disk,
}

impl Trouble {
    /// The installer's word for it.
    fn of(cause: &InstallError) -> Self {
        match cause {
            InstallError::Unsupported => Self::Unsupported,
            InstallError::Network(_) => Self::Network,
            InstallError::Http(_) | InstallError::Older { .. } => Self::Server,
            InstallError::Format(_) | InstallError::Signature | InstallError::Damaged(_) => {
                Self::Damaged
            }
            InstallError::Load(_) => Self::Load,
            InstallError::Disk(..) | InstallError::NotInstalled => Self::Disk,
        }
    }

    /// The sentence the page puts after "did not start".
    pub(in crate::analytics::tuner) fn text(self) -> String {
        t!(match self {
            Self::Unsupported => "analytics.backtest.engine_no_build",
            Self::Network => "analytics.backtest.engine_no_net",
            Self::Server => "analytics.backtest.engine_server",
            Self::Damaged => "analytics.backtest.engine_damaged",
            Self::Load => "analytics.backtest.engine_load",
            Self::Disk => "analytics.backtest.engine_disk",
        })
        .to_string()
    }

    /// Whether another try can end otherwise.
    pub(in crate::analytics::tuner) fn passes(self) -> bool {
        self != Self::Unsupported
    }
}

/// Where what an axis computes with stands, as the page tells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::analytics::tuner) enum EngineState {
    /// The backtest is being looked for on this computer and loaded.
    Opening,
    /// The backtest is not on this computer.
    NotInstalled,
    /// It is being downloaded, per cent done.
    Downloading(u8),
    Ready,
    /// It did not install or load.
    Failed(Trouble),
}

impl EngineState {
    /// The state's sentence, for the card and for the tooltips of the controls it holds;
    /// `None` when there is nothing to say.
    pub(in crate::analytics::tuner::ticks) fn sentence(&self) -> Option<String> {
        match self {
            Self::Opening => Some(t!("analytics.backtest.engine_opening").to_string()),
            Self::NotInstalled => Some(t!("analytics.backtest.engine_off").to_string()),
            Self::Downloading(pct) => {
                Some(t!("analytics.backtest.engine_downloading", pct = pct).to_string())
            }
            Self::Failed(why) => {
                Some(t!("analytics.backtest.engine_failed", error = why.text()).to_string())
            }
            Self::Ready => None,
        }
    }

    /// The label of the button that moves the state on, where one does.
    pub(in crate::analytics::tuner::ticks) fn action(&self) -> Option<String> {
        match self {
            Self::NotInstalled => Some(t!("connect_wizard.local.install").to_string()),
            Self::Failed(why) => why
                .passes()
                .then(|| t!("analytics.sum.error.retry").to_string()),
            Self::Opening | Self::Downloading(_) | Self::Ready => None,
        }
    }
}

/// Where the library stands.
#[derive(Clone, Copy, Debug)]
enum Stand {
    /// Nobody has looked yet.
    Unseen,
    /// Being read off the disk and loaded.
    Opening,
    NotInstalled,
    /// Per cent received.
    Downloading(u8),
    Loaded(Library),
    Failed(Trouble),
}

static STAND: Mutex<Stand> = Mutex::new(Stand::Unseen);

/// The newest build the quiet check has put on disk in this process.
static FETCHED: Mutex<Option<Build>> = Mutex::new(None);

fn stand() -> Stand {
    *STAND.lock().unwrap_or_else(PoisonError::into_inner)
}

fn set(stand: Stand) {
    *STAND.lock().unwrap_or_else(PoisonError::into_inner) = stand;
}

/// Move on from where the library stands, when `from` allows it; answers whether it did, so one
/// click or one look starts one thread.
fn claim(from: impl Fn(&Stand) -> bool, to: Stand) -> bool {
    let mut stand = STAND.lock().unwrap_or_else(PoisonError::into_inner);
    let claimed = from(&stand);
    if claimed {
        *stand = to;
    }
    claimed
}

fn installer() -> &'static Installer {
    static INSTALLER: OnceLock<Installer> = OnceLock::new();
    INSTALLER.get_or_init(|| Installer::new(moon_core::config::paths::backtest_library_dir()))
}

/// Where the library stands, as the page says it.
pub(in crate::analytics::tuner::ticks) fn state() -> EngineState {
    match stand() {
        Stand::Unseen | Stand::Opening => EngineState::Opening,
        Stand::NotInstalled => EngineState::NotInstalled,
        Stand::Downloading(pct) => EngineState::Downloading(pct),
        Stand::Loaded(_) => EngineState::Ready,
        Stand::Failed(why) => EngineState::Failed(why),
    }
}

/// The library, once it is loaded.
pub(in crate::analytics::tuner::ticks) fn loaded() -> Option<Library> {
    match stand() {
        Stand::Loaded(library) => Some(library),
        _ => None,
    }
}

/// Whether a newer build is on disk and waits for the next start: a loaded one is never replaced.
fn newer_waits() -> bool {
    let fetched = *FETCHED.lock().unwrap_or_else(PoisonError::into_inner);
    matches!((stand(), fetched), (Stand::Loaded(library), Some(build)) if build > library.build())
}

/// The line that says so, under the parameters; `None` while there is nothing to say.
pub(in crate::analytics::tuner::ticks) fn newer_el(p: MoonPalette, cx: &App) -> Option<AnyElement> {
    newer_waits().then(|| {
        div()
            .debug_selector(|| "an-tapes-newer-engine".to_string())
            .w_full()
            .flex_none()
            .px(design::ui_px(cx, 12.0))
            .py(design::ui_px(cx, 4.0))
            .border_t_1()
            .border_color(moon(p.border))
            .when(design::is_facet(cx), |el| {
                design::facet_top_rule(el, design::facet_ink(p, design::FACET_PANEL_RULE))
            })
            .text_size(design::t_caption(cx))
            .font_family(design::ui_font())
            .text_color(moon(p.text_muted))
            .child(t!("analytics.backtest.engine_newer").to_string())
            .into_any_element()
    })
}

/// Run `work` on a thread of its own and stand where it says.
fn run(work: impl FnOnce() -> Stand + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("backtest-library".into())
        .spawn(move || set(work()));
    if let Err(error) = spawned {
        log::warn!("backtest: no thread for the library: {error}");
        set(Stand::Failed(Trouble::Load));
    }
}

/// Look for an installed library and load it, once per process. No network.
pub(crate) fn look() {
    if claim(|stand| matches!(stand, Stand::Unseen), Stand::Opening) {
        run(|| match installer().open() {
            Ok(library) => Stand::Loaded(library),
            Err(InstallError::NotInstalled) => Stand::NotInstalled,
            Err(cause) => {
                log::warn!("backtest: the installed library did not load: {cause}");
                Stand::Failed(Trouble::of(&cause))
            }
        });
    }
}

/// Download the published library and load it, the only way it gets on this computer: asked for by
/// the page that lacks it ([`AnalyticsView::watch_engine`]) and by its button.
fn download() {
    let from = |stand: &Stand| match stand {
        Stand::NotInstalled => true,
        Stand::Failed(why) => why.passes(),
        _ => false,
    };
    if !claim(from, Stand::Downloading(0)) {
        return;
    }
    run(|| {
        let updated = installer().update(&|seen: Download| {
            let pct = (seen.received * 100)
                .checked_div(seen.total)
                .unwrap_or_default();
            set(Stand::Downloading(pct.min(100) as u8));
        });
        match (installer().open(), updated) {
            (Ok(library), _) => Stand::Loaded(library),
            // What stopped the download says more than what the disk then lacked.
            (Err(_), Err(cause)) | (Err(cause), Ok(_)) => {
                log::warn!("backtest: the library was not installed: {cause}");
                Stand::Failed(Trouble::of(&cause))
            }
        }
    });
}

/// Keep an installed library current for as long as the terminal runs: at the start and every six
/// hours after. Until the "Backtest" page has installed it nothing is asked of the network.
pub(crate) fn keep_current() {
    let spawned = std::thread::Builder::new()
        .name("backtest-update".into())
        .spawn(|| {
            loop {
                refresh();
                std::thread::sleep(CHECK_EVERY);
            }
        });
    if let Err(error) = spawned {
        log::warn!("backtest: no thread to keep the library current: {error}");
    }
}

/// Ask for a newer build of an installed library; it waits on disk for the next start, unless
/// none is loaded yet.
fn refresh() {
    if installer().newest().is_none() {
        return;
    }
    match installer().update(&|_| {}) {
        Ok(Update::Installed(build)) => {
            *FETCHED.lock().unwrap_or_else(PoisonError::into_inner) = Some(build);
        }
        Ok(Update::Current(_)) => {}
        Err(cause) => log::info!("backtest: no newer library: {cause}"),
    }
}

impl AnalyticsView {
    /// The card's button: install the library, or try again after a failure.
    pub(in crate::analytics::tuner::ticks) fn install_backtest(&mut self, cx: &mut Context<Self>) {
        download();
        self.watch_engine(cx);
        cx.notify();
    }

    /// Install a library this computer lacks and follow one that is on its way, repainting as it
    /// moves. Called from every paint of the page: one watch per window, none once the library
    /// stands still.
    ///
    /// The page installs by itself once a process: a try that fails stands as [`Stand::Failed`],
    /// and the button is what tries again. The chart bench stays off the network and keeps the
    /// button for the first install too.
    pub(in crate::analytics::tuner::ticks) fn watch_engine(&mut self, cx: &mut Context<Self>) {
        if matches!(stand(), Stand::NotInstalled) && moon_core::fixture::active().is_none() {
            download();
        }
        let moving = |state: &EngineState| {
            matches!(state, EngineState::Opening | EngineState::Downloading(_))
        };
        let mut shown = state();
        if self.engine_watch.is_some() || !moving(&shown) {
            return;
        }
        self.engine_watch = Some(cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            loop {
                executor.timer(WATCH).await;
                let now = state();
                if now == shown {
                    continue;
                }
                shown = now;
                let over = !moving(&shown);
                cx.update(|cx| {
                    let _ = this.update(cx, |this, cx| {
                        if over {
                            this.engine_watch = None;
                        }
                        // A page out of sight reads where the library stands when it is back.
                        if this.axis_on_screen(TicksAxis::Backtest) {
                            cx.notify();
                        }
                    });
                });
                if over {
                    return;
                }
            }
        }));
    }
}
