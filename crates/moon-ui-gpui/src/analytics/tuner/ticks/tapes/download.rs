//! The window that orders tapes from the exchanges and shows how they come. It is a window of its own
//! and not a part of the page: a download goes on whatever is closed, and is looked at from the status
//! bar as well.
//!
//! Everything it shows of the downloads is the snapshot of `backend::tape_download`, kept here as it
//! was last told: no paint reads an entity, so the page of the order is not painted anew with every
//! step of a download it does not show.

mod coins;
mod form;
mod jobs;
mod page;
mod period;
#[cfg(test)]
mod tests;
mod weigh;
mod words;

pub(super) use page::Followed;

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::db::backtest_sets;
use moon_core::market::tape_download::Snapshot;
use moon_ui::{
    MoonBackgroundPolicy, MoonPalette, MoonTabItem, MoonTabStrip, MoonWindowFrame,
    MoonWindowFrameControls, Root, h_flex, v_flex,
};
use rust_i18n::t;

use crate::Backend;
use crate::backend::tape_download::{Opener, TapeDownloads};
use crate::design::{self, moon, moon_alpha};
use form::Form;

/// The smallest the window is any use at, design px.
pub(crate) const MIN_SIZE: (f32, f32) = (440.0, 380.0);

const HEADER_H: f32 = 32.0;

/// What the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    /// A new download is put together.
    Order,
    /// The downloads there are.
    Jobs,
}

/// The one window there is.
#[derive(Default)]
struct Opened(Option<(AnyWindowHandle, WeakEntity<DownloadWindow>)>);

impl Global for Opened {}

/// Pair the initial tool size and its native minimum at the application zoom,
/// even when the status bar belongs to a workspace with a private zoom.
fn opening_geometry(cx: &App) -> (crate::window::windowing::ToolWindow, Size<Pixels>) {
    let zoom = crate::design::window_look::common_zoom(cx);
    (
        crate::window::windowing::ToolWindow::TapeDownload { zoom },
        size(px(MIN_SIZE.0 * zoom), px(MIN_SIZE.1 * zoom)),
    )
}

/// The initial frame and subsequent locale changes share the same caption.
fn title(_: &App) -> String {
    t!("backtest_download.title").to_string()
}

/// Open the window on a page, or bring up the one there is and turn it to that page.
///
/// Args:
///     from: The window it is asked for in: it opens on that one's screen.
pub(crate) fn open(backend: &Entity<Backend>, page: Page, from: &Window, cx: &mut App) {
    if let Some((handle, view)) = cx.default_global::<Opened>().0.clone() {
        let shown = handle.update(cx, |_, window, cx| {
            let _ = view.update(cx, |view, cx| view.show(page, cx));
            window.activate_window();
        });
        if shown.is_ok() {
            return;
        }
    }
    // Keep ownership with a main window so that closing Analytics leaves downloads open.
    let asked_in = from.window_handle();
    let mains = &backend.read(cx).group_windows;
    let mut mains = mains.values().map(|main| AnyWindowHandle::from(*main));
    let owner = mains.clone().find(|main| *main == asked_in);
    let owner = owner.or_else(|| mains.next()).unwrap_or(asked_in);
    let display = crate::window::windowing::window_display_id(from, cx);
    let (tool, minimum) = opening_geometry(cx);
    let opts = tool.tool_window_options(title(cx), None, minimum, Some(owner), display, cx);
    let backend = backend.clone();
    let span = crate::diag::stall::span(crate::diag::stall::StallKind::Open, "tape-download");
    let opened = cx.open_window(opts, move |window, cx| {
        crate::window::windowing::configure_shell_clear_color(window, cx);
        let view = cx.new(|cx| DownloadWindow::new(backend, page, window, cx));
        cx.default_global::<Opened>().0 = Some((window.window_handle(), view.downgrade()));
        cx.new(|cx| {
            crate::window::windowing::frame(
                Root::new(view, window, cx).background_policy(MoonBackgroundPolicy::Opaque),
            )
        })
    });
    drop(span);
    match opened {
        Ok(handle) => {
            crate::window::titles::track(handle.into(), true, title, cx);
            crate::window::windowing::activate_new_window(handle.into(), cx);
        }
        Err(error) => log::warn!("the window of the tape downloads did not open: {error:#}"),
    }
}

/// Have a click on the status bar's entry open the downloads.
pub(crate) fn answer_status_bar(backend: &Entity<Backend>, cx: &mut App) {
    let weak = backend.downgrade();
    let opener: Opener = Rc::new(move |window, cx| {
        if let Some(backend) = weak.upgrade() {
            open(&backend, Page::Jobs, window, cx);
        }
    });
    let downloads = backend.read(cx).tape_download.clone();
    downloads.update(cx, |of, _| of.set_opener(opener));
}

/// The collections, for the names of what the downloads fill and for a choice where a new one goes.
#[derive(Default)]
struct Collections {
    names: HashMap<i64, String>,
    /// The sets the downloads were of when these were read.
    read_for: BTreeSet<i64>,
}

pub(crate) struct DownloadWindow {
    backend: Entity<Backend>,
    downloads: Entity<TapeDownloads>,
    page: Page,
    form: Form,
    /// The downloads as they were last told.
    snapshot: Arc<Snapshot>,
    collections: Collections,
    /// Why the last thing asked for was not done.
    said: Option<String>,
    focus: FocusHandle,
}

impl DownloadWindow {
    fn new(
        backend: Entity<Backend>,
        page: Page,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let downloads = backend.read(cx).tape_download.clone();
        cx.observe(&downloads, |this, downloads, cx| {
            let was = std::mem::replace(&mut this.snapshot, downloads.read(cx).snapshot());
            let ids: BTreeSet<i64> = this.snapshot.jobs.iter().map(|job| job.set).collect();
            if ids != this.collections.read_for {
                this.read_collections(ids, cx);
            }
            // The page of the order tells of the downloads only how many there are.
            let is_seen = this.page == Page::Jobs
                || jobs::waiting(&was) != jobs::waiting(&this.snapshot)
                || was.jobs.is_empty() != this.snapshot.jobs.is_empty();
            if is_seen {
                cx.notify();
            }
        })
        .detach();
        // A core that connects brings the exchange's list of coins.
        cx.observe(&backend, |this, _, cx| this.look_for_coins(cx))
            .detach();
        // Meanwhile a set may have got another name, a day may have passed, or room been made.
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                return;
            }
            this.read_collections(this.collections.read_for.clone(), cx);
            this.form.look_again(&this.backend, cx);
            if this.page == Page::Order && this.form.weigh.may_have_passed() {
                this.weigh(cx);
            }
            cx.notify();
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let snapshot = downloads.read(cx).snapshot();
        let mut this = Self {
            form: Form::new(&backend, window, cx),
            backend,
            downloads,
            page,
            collections: Collections::default(),
            snapshot,
            said: None,
            focus,
        };
        let ids = this.snapshot.jobs.iter().map(|job| job.set).collect();
        this.read_collections(ids, cx);
        this.look_for_coins(cx);
        this
    }

    /// Turn to a page.
    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        self.page = page;
        self.said = None;
        if page == Page::Order {
            // What a download has brought meanwhile is not to be fetched again.
            self.weigh(cx);
        }
        cx.notify();
    }

    fn read_collections(&mut self, of: BTreeSet<i64>, cx: &mut Context<Self>) {
        self.collections.read_for = of;
        cx.spawn(async move |this, cx| {
            let heads = cx.background_spawn(async { backtest_sets::heads() }).await;
            let _ = this.update(cx, |this, cx| {
                let heads = match heads {
                    Ok(heads) => heads,
                    Err(error) => {
                        log::warn!("[x] tapes: the sets cannot be read: {error:#}");
                        return;
                    }
                };
                let of_stretches = heads.into_iter().filter(|head| head.rule.is_none());
                let names = of_stretches.map(|head| (head.id, head.name)).collect();
                if this.collections.names != names {
                    this.collections.names = names;
                    this.form.forget_gone(&this.collections.names);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The row of the two pages.
    fn tabs(&self, p: MoonPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        const PAGES: [Page; 2] = [Page::Order, Page::Jobs];
        let label = |page| match (page, jobs::waiting(&self.snapshot)) {
            (Page::Order, _) => t!("backtest_download.tab.order").to_string(),
            (Page::Jobs, 0) => t!("backtest_download.tab.jobs").to_string(),
            (Page::Jobs, n) => t!("backtest_download.tab.jobs_n", n = n).to_string(),
        };
        let view = cx.entity();
        let strip = MoonTabStrip::new("tape-download-tabs")
            .padding_left(8.0)
            .gap(4.0)
            .items(PAGES.map(|page| MoonTabItem::new(label(page)).selected(page == self.page)))
            .on_click(move |ix, _, _, app| {
                if let Some(&page) = PAGES.get(ix) {
                    view.update(app, |this, cx| this.show(page, cx));
                }
            });
        div()
            .w_full()
            .flex_none()
            .h(design::tab_strip_h(cx))
            .child(design::chrome_tab_strip(strip, p, window, cx))
            .into_any_element()
    }
}

impl Focusable for DownloadWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DownloadWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let chrome_width = crate::window::windowing::responsive_width(window);
        let tabs = self.tabs(p, window, cx);
        let page = match self.page {
            Page::Order => self.order_page(p, cx),
            Page::Jobs => self.jobs_page(p, cx),
        };
        v_flex()
            .track_focus(&self.focus)
            // Whatever has the keyboard first (a menu, a calendar) takes its own Escape.
            .on_key_down(|event: &KeyDownEvent, window, _| {
                let key = &event.keystroke;
                if key.key == "escape" && !key.modifiers.modified() {
                    window.remove_window();
                }
            })
            .size_full()
            .relative()
            .when(!design::is_facet(cx), |el| el.bg(moon(p.shell)))
            .text_color(moon(p.text))
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .child(header(p, cx))
            .child(tabs)
            .child(page)
            .child(
                MoonWindowFrame::tool("tape-download-frame-hit", chrome_width)
                    .controls(MoonWindowFrameControls::MinimizeMaximizeClose)
                    .header_height(HEADER_H)
                    .leading_inset(design::titlebar_leading_inset())
                    .show_controls(design::show_custom_window_controls())
                    .hit_overlay(),
            )
    }
}

fn header(p: MoonPalette, cx: &App) -> impl IntoElement {
    let facet = design::is_facet(cx);
    h_flex()
        .relative()
        .flex_none()
        .w_full()
        .h(design::fit_h_px(cx, HEADER_H, 14.0, 9.0))
        .justify_between()
        .pl(design::ui_px(cx, design::titlebar_leading_inset()))
        .pr(design::ui_px(cx, design::HEADER_PAD_X))
        .when(!facet, |el| el.bg(moon(p.shell_high)))
        .border_b(px(1.0))
        .border_color(moon_alpha(p.border, 1.0))
        .when(facet, |el| {
            design::facet_bottom_rule(el, design::facet_ink(p, design::FACET_CHROME_RULE))
        })
        .child(
            MoonWindowFrame::tool("tape-download-titlebar", 0.0)
                .title_cluster(t!("backtest_download.title").to_string(), cx)
                .h_full()
                .flex_1()
                .min_w_0(),
        )
        .when(design::show_custom_window_controls(), |el| {
            el.child(
                MoonWindowFrame::tool("tape-download-frame", 0.0)
                    .controls(MoonWindowFrameControls::MinimizeMaximizeClose)
                    .header_height(HEADER_H)
                    .show_controls(true)
                    .visual_controls(cx),
            )
        })
}
