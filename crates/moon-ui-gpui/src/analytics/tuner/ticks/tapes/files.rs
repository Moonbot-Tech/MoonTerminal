//! Tapes as files, the page's side of [`moon_core::market::share`]: what the user means goes into
//! one file, files come back as a collection. The work is off the UI thread; what is under way and
//! what came of the last one stand in one line under the list ([`FilesState`]).
//!
//! Files come in one way whatever brought them — the button, a drop on the page, Ctrl+V — and
//! through one dialog ([`insert`]), which looks inside, asks what the files do not say ([`groups`])
//! and hands the answers over to be put in ([`AnalyticsView::put_files`]).

mod groups;
mod insert;
mod words;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::paths;
use moon_core::db::backtest_sets::{self as sets, SetHead, SetMarket};
use moon_core::db::tuner::ticks::tapes::Tape;
use moon_core::market::share::{
    self, Answer, Hints, Look, PutError, Save, Step, Stores, Stretch, To, Totals,
};
use moon_core::market::trade_replay::trade_cache;
use moon_core::market::trade_replay::venue_caps::TickValue;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonSize, MoonButtonVariant,
    MoonContextMenuWindowExt as _, MoonMenuItem, MoonPalette, MoonWindowExt as _, h_flex,
};
use rust_i18n::t;

use super::super::axis::TicksAxis;
use super::sets::{Chosen, stretch_of};
use super::tree::Picked;
use crate::analytics::AnalyticsView;
use crate::design::{self, moon, moon_alpha};

/// How often work under way is looked at.
const LOOK: Duration = Duration::from_millis(250);

/// How far work has got, and whether it is to go on: shared by the thread that does it and the page
/// that shows it.
#[derive(Default)]
pub(super) struct Gauge {
    done: AtomicUsize,
    total: AtomicUsize,
    pub(super) stop: AtomicBool,
    over: AtomicBool,
}

impl Gauge {
    /// Take a step; whether to go on.
    pub(super) fn step(&self, step: Step) -> bool {
        self.done.store(step.done, Ordering::Relaxed);
        self.total.store(step.total, Ordering::Relaxed);
        !self.stop.load(Ordering::Relaxed)
    }

    pub(super) fn progress(&self) -> (usize, usize) {
        let of = |count: &AtomicUsize| count.load(Ordering::Relaxed);
        (of(&self.done), of(&self.total))
    }

    pub(super) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// The work is over, however it ended.
    pub(super) fn end(&self) {
        self.over.store(true, Ordering::Relaxed);
    }

    /// Repaint a view as the work goes on, until it is over or the view is gone.
    pub(super) fn follow<V: 'static>(self: &Arc<Self>, cx: &Context<V>) {
        let gauge = Arc::clone(self);
        cx.spawn(async move |view, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let mut shown = gauge.progress();
            while !gauge.over.load(Ordering::Relaxed) {
                executor.timer(LOOK).await;
                let now = gauge.progress();
                if now == shown {
                    continue;
                }
                shown = now;
                let gone = cx.update(|cx| view.update(cx, |_, cx| cx.notify()).is_err());
                if gone {
                    return;
                }
            }
        })
        .detach();
    }
}

/// What came of the last work.
struct Told {
    text: String,
    /// What was left out and why, a line each.
    more: String,
    bad: bool,
    /// The file that was written.
    path: Option<PathBuf>,
}

impl Told {
    fn plain(text: String) -> Self {
        Self {
            text,
            more: String::new(),
            bad: false,
            path: None,
        }
    }

    fn bad(text: String) -> Self {
        Self {
            bad: true,
            ..Self::plain(text)
        }
    }
}

/// The files' part of the page's state.
#[derive(Default)]
pub(in crate::analytics::tuner) struct FilesState {
    /// What is under way, and whether files are being written; read otherwise.
    job: Option<(Arc<Gauge>, bool)>,
    told: Option<Told>,
    /// Whether something else was asked for while that was under way, and was not begun.
    missed: bool,
}

/// What putting files in came to.
struct Landed {
    totals: Totals,
    stopped: bool,
    /// Why some were refused, a line each.
    refused: String,
    /// The collection they are in; `None` when none of them is.
    set: Option<Kept>,
}

/// The collection stretches went into.
struct Kept {
    id: i64,
    name: String,
    /// The one that was asked for and could not be written, and why.
    instead_of: Option<(String, String)>,
}

/// A stretch as the files' side names it.
pub(super) fn shared(of: &sets::Stretch) -> Stretch {
    Stretch {
        exchange: of.at.exchange.clone(),
        market: of.at.market.clone(),
        from_ms: of.from_ms,
        to_ms: of.to_ms,
    }
}

/// The same back.
fn kept(of: Stretch) -> sets::Stretch {
    sets::Stretch {
        at: SetMarket {
            exchange: of.exchange,
            market: of.market,
        },
        from_ms: of.from_ms,
        to_ms: of.to_ms,
    }
}

/// This computer's zone at a moment, minutes east of UTC: what a chart Moonbot saved here is on.
fn zone_at(unix_ms: i64) -> i32 {
    (moon_core::util::time::local_utc_offset_ms_at(unix_ms) / 60_000) as i32
}

/// The path the user chose, with the ending of the name that was offered when he typed none. The
/// system asked whether to replace the name as it was typed and no other, so one that the ending
/// makes and that is taken gets a number.
fn with_ending(path: PathBuf, offered: &str, taken: impl Fn(&Path) -> bool) -> PathBuf {
    let Some(ending) = Path::new(offered).extension() else {
        return path;
    };
    if path
        .extension()
        .is_some_and(|own| own.eq_ignore_ascii_case(ending))
    {
        return path;
    }
    let ending = ending.to_string_lossy();
    let named = |number: &str| {
        let mut name = path.clone().into_os_string();
        name.push(format!("{number}.{ending}"));
        PathBuf::from(name)
    };
    std::iter::once(named(""))
        .chain(numbers().map(|number| named(&number)))
        .find(|path| !taken(path))
        .unwrap_or(path)
}

/// What tells a second one of a name from the first.
fn numbers() -> impl Iterator<Item = String> {
    (2..).map(|n| format!(" ({n})"))
}

/// Put stretches into a collection, or make one of this name. One that was deleted while the files
/// were read is made anew. One that cannot be written is left as it is and a new one is made beside
/// it: the tapes are in the store by now, and nothing else keeps them.
fn collect(into: Result<(i64, String), String>, of: &[sets::Stretch]) -> anyhow::Result<Kept> {
    let (name, instead_of) = match into {
        Err(name) => (name, None),
        Ok((id, name)) => match sets::add(id, of) {
            Ok(Some(_)) => {
                let instead_of = None;
                return Ok(Kept {
                    id,
                    name,
                    instead_of,
                });
            }
            Ok(None) => (name, None),
            Err(cause) => {
                log::warn!("[x] tapes: a collection took no tapes, a new one is made: {cause:#}");
                let heads = sets::heads().unwrap_or_default();
                let other = other_name(&name, |of| heads.iter().any(|head| head.name == of));
                (other, Some((name, format!("{cause:#}"))))
            }
        },
    };
    let (id, _) = sets::add_collection(&name, of)?;
    Ok(Kept {
        id,
        name,
        instead_of,
    })
}

/// A name beside one that is there.
fn other_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let other = numbers().map(|number| format!("{name}{number}"));
    { other }.find(|name| !taken(name)).unwrap_or_default()
}

impl AnalyticsView {
    /// The stores files are written from and put into; `None` without the tape store.
    fn share_stores(&self, cx: &App) -> Option<Stores> {
        let source = self.backend.read(cx).session.market_source();
        Some(Stores {
            trades: trade_cache::handle()?,
            klines: source.kline_cache(),
            prices: Some(paths::market_prices_db_path_no_create()).filter(|path| path.exists()),
        })
    }

    /// Whether files are being written or put in.
    pub(super) fn has_files_job(&self) -> bool {
        self.ticks[TicksAxis::Backtest].tapes.files.job.is_some()
    }

    fn files(&mut self) -> &mut FilesState {
        &mut self.ticks[TicksAxis::Backtest].tapes.files
    }

    /// Say what came of a wish that began no work.
    pub(super) fn tell_files(&mut self, text: String, cx: &mut Context<Self>) {
        self.tell(Told::bad(text), cx);
    }

    /// Say something that is no trouble.
    pub(super) fn note_files(&mut self, text: String, cx: &mut Context<Self>) {
        self.tell(Told::plain(text), cx);
    }

    fn tell(&mut self, told: Told, cx: &mut Context<Self>) {
        self.fold_tapes(false);
        let files = self.files();
        (files.told, files.missed) = (Some(told), false);
        cx.notify();
    }

    /// Take away what was said: something else is asked for now.
    pub(super) fn hush_files(&mut self) {
        let files = self.files();
        (files.told, files.missed) = (None, false);
    }

    /// Whether the files' work under way keeps another from beginning. The user is told so.
    pub(super) fn is_busy_with_files(&mut self, cx: &mut Context<Self>) -> bool {
        let busy = self.has_files_job();
        if busy {
            self.files().missed = true;
            self.fold_tapes(false);
            cx.notify();
        }
        busy
    }

    /// Only an explicit dismissal is silent. A missing file picker needs a visible reason.
    fn file_choice<T>(
        &mut self,
        choice: anyhow::Result<Option<T>>,
        cx: &mut Context<Self>,
    ) -> Option<T> {
        match choice {
            Ok(value) => value,
            Err(error) => {
                log::warn!("analytics: tape file dialog failed — {error}");
                self.tell_files(
                    t!("backtest_files.dialog_failed", error = error).to_string(),
                    cx,
                );
                None
            }
        }
    }

    /// Save stretches as a file: one as a `.bin`, several as a `.zip`. Asks where to.
    ///
    /// Args:
    ///     name: What they are called together; empty for nothing.
    pub(super) fn save_file(&mut self, name: String, of: Vec<Stretch>, cx: &mut Context<Self>) {
        if self.is_busy_with_files(cx) {
            return;
        }
        if of.is_empty() {
            self.tell_files(t!("backtest_files.empty").to_string(), cx);
            return;
        }
        let offered = Save {
            name: &name,
            stretches: &of,
            worth: &|_| TickValue::Unknown,
            btc: &|_| None,
        }
        .file_name();
        let chosen = cx.prompt_for_new_path(
            &paths::preset_export_home().unwrap_or_default(),
            Some(&offered),
        );
        cx.spawn(async move |this, cx| {
            if let Ok(choice) = chosen.await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(path) = this.file_choice(choice, cx) {
                        this.write_file(name, of, with_ending(path, &offered, Path::exists), cx);
                    }
                });
            }
        })
        .detach();
    }

    /// The button of the list's bar: what the user means of the list goes into a file.
    pub(super) fn save_file_button(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let n = self.ticks[TicksAxis::Backtest].tapes.meant_places().count();
        MoonButton::new("an-tapes-save-file")
            .variant(MoonButtonVariant::Soft)
            .size(MoonButtonSize::density(cx))
            .leading_icon(MoonButtonIconSlot::new("icons/file.svg").color(p.text_soft))
            .tooltip(t!("backtest_files.save_tip", n = n).to_string())
            .disabled(n == 0 || self.has_files_job())
            .on_click(cx.listener(|this, _, _, cx| {
                let tapes = &this.ticks[TicksAxis::Backtest].tapes;
                let of: Vec<_> = tapes.meant_stretches().iter().map(shared).collect();
                this.save_file(this.files_name(&of), of, cx);
            }))
            .render()
            .into_any_element()
    }

    /// What stretches are called together in a file: as the set they are of, else by their coins when
    /// those are few.
    fn files_name(&self, of: &[Stretch]) -> String {
        /// More coins than this are no name.
        const FEW: usize = 3;
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        if let Some(head) = tapes.set() {
            return head.name.clone();
        }
        let listed = tapes.data().map_or(&[][..], |listed| &listed.list.tapes);
        let mut coins: Vec<&str> = Vec::new();
        for of in of {
            let is_of =
                |tape: &&Tape| *tape.exchange_key == *of.exchange && *tape.market == *of.market;
            let coin = listed
                .iter()
                .find(is_of)
                .map_or(&*of.market, |tape| &*tape.coin);
            if !coins.contains(&coin) {
                coins.push(coin);
            }
            if coins.len() > FEW {
                return String::new();
            }
        }
        coins.join(" ")
    }

    /// The menu of a row: what can be done with it, or with the highlighted rows it is one of.
    pub(super) fn row_menu(
        &self,
        row: &Picked,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let of: Vec<_> = tapes.meant_by(row).into_iter().map(stretch_of).collect();
        let n = of.len();
        let (keep, save) = (of.clone(), of);
        let (view, saver) = (cx.entity(), cx.entity());
        let items = vec![
            MoonMenuItem::with_key(
                "row-keep",
                t!("analytics.backtest.sets.save_picked", n = n).to_string(),
            )
            .disabled(n == 0)
            .on_click(move |_, window, app| {
                window.close_context_menu(app);
                let of = keep.clone();
                view.update(app, |this, cx| this.keep_stretches(of, window, cx));
            }),
            MoonMenuItem::with_key("row-file", t!("backtest_files.save").to_string())
                .disabled(n == 0 || self.has_files_job())
                .on_click(move |_, window, app| {
                    window.close_context_menu(app);
                    let of: Vec<_> = save.iter().map(shared).collect();
                    saver.update(app, |this, cx| this.save_file(this.files_name(&of), of, cx));
                }),
        ];
        window.open_fitted_moon_context_menu(cx, "an-tapes-row-menu", at, items, 180.0, 560.0);
    }

    /// Save a whole set as a file: a collection wherever its stretches lie, a condition as it stands
    /// over the page's period.
    pub(super) fn save_set_file(&mut self, id: i64, cx: &mut Context<Self>) {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let Some(head) = tapes.sets.heads.iter().find(|head| head.id == id).cloned() else {
            return;
        };
        if let Some(rule) = &head.rule {
            match tapes.rule_stretches(rule) {
                Some(of) => self.save_file(head.name, of.iter().map(shared).collect(), cx),
                None => self.tell_files(t!("backtest_files.list_unread").to_string(), cx),
            }
            return;
        }
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let read = executor
                .spawn(async move { sets::stretches_of(id, (i64::MIN, i64::MAX)) })
                .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| match read {
                    Ok(of) => this.save_file(head.name, of.iter().map(shared).collect(), cx),
                    Err(cause) => this.tell_files(super::sets_panel::failed(&cause), cx),
                });
            });
        })
        .detach();
    }

    /// Write the file.
    fn write_file(
        &mut self,
        name: String,
        of: Vec<Stretch>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.is_busy_with_files(cx) {
            return;
        }
        let Some(stores) = self.share_stores(cx) else {
            self.tell_files(t!("backtest_files.no_store").to_string(), cx);
            return;
        };
        let speak = self.exchange_cores(cx);
        let worths = self.worths(cx);
        let gauge = Arc::new(Gauge::default());
        let shared = Arc::clone(&gauge);
        self.start_files_job(
            (gauge, true),
            cx,
            move || {
                let btc = |exchange: &str| speak.get(exchange).and_then(|at| at.btc.clone());
                // A store that does not answer here does not give the prints either.
                let worth = |of: &Stretch| {
                    (worths.of(&of.exchange, &of.market)).unwrap_or(TickValue::Unknown)
                };
                let save = Save {
                    name: &name,
                    stretches: &of,
                    worth: &worth,
                    btc: &btc,
                };
                share::save(&save, To::File(&path), &stores, &|step| shared.step(step))
            },
            |this, saved, _| {
                this.files().told = Some(match saved {
                    Ok(saved) => words::saved(saved),
                    Err(cause) => words::unsaved(cause),
                });
            },
        );
    }

    /// Put files in as the user answered, then make a collection of them or add them to one.
    ///
    /// Args:
    ///     into: The collection they go into; a new one of this name otherwise.
    fn put_files(
        &mut self,
        look: Arc<Look>,
        answers: Vec<Answer>,
        into: Result<(i64, String), String>,
        cx: &mut Context<Self>,
    ) {
        if self.is_busy_with_files(cx) {
            return;
        }
        let Some(stores) = self.share_stores(cx) else {
            return;
        };
        let exchanges = self.known_exchanges(cx);
        let gauge = Arc::new(Gauge::default());
        let shared = Arc::clone(&gauge);
        self.start_files_job(
            (gauge, false),
            cx,
            move || {
                let hints = Hints {
                    exchanges: &exchanges,
                    zone: &zone_at,
                };
                let put = share::put(&look, &answers, &hints, &stores, &|step| shared.step(step));
                let put = put.map_err(Ok::<PutError, anyhow::Error>)?;
                let of: Vec<sets::Stretch> = put.stretches().into_iter().map(kept).collect();
                let landed = Landed {
                    totals: put.totals(),
                    stopped: put.stopped,
                    refused: words::refused(&look, &put.placed),
                    set: match (of.is_empty(), into) {
                        (true, _) => None,
                        (false, into) => Some(collect(into, &of).map_err(Err)?),
                    },
                };
                // The collection names the tapes from here on, and the store may be cleaned again.
                drop(put);
                Ok(landed)
            },
            |this, landed: Result<Landed, Result<PutError, anyhow::Error>>, cx| {
                let landed = match landed {
                    Ok(landed) => landed,
                    Err(cause) => {
                        let text = match cause {
                            Ok(cause) => words::not_put(cause),
                            Err(cause) => super::sets_panel::failed(&cause),
                        };
                        this.files().told = Some(Told::bad(text));
                        // Tapes may have been stored before it failed.
                        this.reload_tapes_list(true, cx);
                        return;
                    }
                };
                this.files().told = Some(words::landed(&landed));
                let Some(Kept { id, name, .. }) = landed.set else {
                    return;
                };
                let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                sets.said = None;
                if !sets.heads.iter().any(|head| head.id == id) {
                    let rule = None;
                    sets.heads.push(SetHead { id, name, rule });
                }
                this.weigh_sets(cx);
                // The tapes are new to the list, and the set is laid over it when it is read.
                this.reload_tapes_list(true, cx);
                this.choose_set(Chosen::Set(id), cx);
            },
        );
    }

    /// Do work with files off the UI thread, one at a time.
    fn start_files_job<T: Send + 'static>(
        &mut self,
        job: (Arc<Gauge>, bool),
        cx: &mut Context<Self>,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let gauge = Arc::clone(&job.0);
        gauge.follow(cx);
        // What it comes to is told under the list.
        self.fold_tapes(false);
        let files = self.files();
        files.told = None;
        files.missed = false;
        files.job = Some(job);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let made = executor.spawn(async move { work() }).await;
            gauge.end();
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.files().job = None;
                    this.fold_tapes(false);
                    then(this, made, cx);
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    /// The exchanges the terminal knows, by their keys: those of its cores and of its tapes.
    fn known_exchanges(&self, cx: &Context<Self>) -> Vec<String> {
        let mut known: Vec<String> = (self.exchange_cores(cx).into_keys())
            .map(|exchange| exchange.to_string())
            .collect();
        let base = self.ticks[TicksAxis::Backtest].tapes.base.as_ref();
        for tape in base.iter().flat_map(|(base, _)| &base.list.tapes) {
            if !known
                .iter()
                .any(|exchange| **exchange == *tape.exchange_key)
            {
                known.push(tape.exchange_key.to_string());
            }
        }
        known.sort();
        known
    }

    /// Choose files to put in.
    pub(super) fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t!("backtest_files.insert").to_string().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(choice) = chosen.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(paths) = this.file_choice(choice, cx) {
                        this.open_files(paths, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// What the insert button does. Copied files reach the page on Windows and macOS alone: MoonUI
    /// gives none of a Linux clipboard's.
    pub(super) fn insert_tip(&self) -> String {
        let mut tip = t!("backtest_files.insert_tip").to_string();
        if !cfg!(target_os = "linux") {
            tip = format!("{tip} {}", t!("backtest_files.paste_tip"));
        }
        tip
    }

    /// Let a page take files dropped on it.
    pub(in crate::analytics::tuner) fn takes_files(
        &self,
        page: Stateful<Div>,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        page.drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(moon_alpha(p.accent, 0.08)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.open_files(paths.paths().to_vec(), window, cx);
            }))
            .into_any_element()
    }

    /// Files copied in the system's file manager and pasted on the page. A field with the focus
    /// takes the key itself and this is not asked.
    pub(in crate::analytics) fn paste_files(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &ev.keystroke;
        let pastes = key.modifiers.secondary() && !key.modifiers.alt && !key.modifiers.shift;
        if !(pastes && key.key == "v" && self.axis_on_screen(TicksAxis::Backtest)) {
            return;
        }
        let Some(clip) = cx.read_from_clipboard() else {
            return;
        };
        let paths = clip.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
            _ => None,
        });
        if let Some(paths) = paths.filter(|paths| !paths.is_empty()) {
            cx.stop_propagation();
            self.open_files(paths, window, cx);
        }
    }

    /// The line under the list: work under way, or what came of the last.
    pub(super) fn files_line(&self, p: MoonPalette, cx: &Context<Self>) -> Option<AnyElement> {
        let files = &self.ticks[TicksAxis::Backtest].tapes.files;
        let button = |id: &'static str, label: String| {
            MoonButton::new(id)
                .variant(MoonButtonVariant::Soft)
                .size(MoonButtonSize::density(cx))
                .mono(false)
                .label(label)
        };
        let row = h_flex()
            .id("an-tapes-files")
            .debug_selector(|| "an-tapes-files".into())
            .w_full()
            .flex_none()
            .flex_wrap()
            .items_center()
            .px(design::ui_px(cx, 10.0))
            .py(design::ui_px(cx, 4.0))
            .gap(design::ui_px(cx, 8.0))
            .border_t_1()
            .border_color(moon(p.border))
            .when(design::is_facet(cx), |el| {
                design::facet_top_rule(el, design::facet_ink(p, design::FACET_PANEL_RULE))
            })
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx))
            .text_color(moon(p.text_soft));
        let missed = files.missed.then(|| {
            let text = t!("backtest_files.busy").to_string();
            div().min_w_0().text_color(moon(p.amber)).child(text)
        });
        if let Some((gauge, saves)) = &files.job {
            let (n, m) = gauge.progress();
            // Putting in goes over the files twice: they are checked, then written.
            let half = m / 2;
            let (key, n, m) = match saves {
                true => ("backtest_files.saving", n, m),
                false if n < half => ("backtest_files.checking", n, half),
                false => ("backtest_files.inserting", n - half, half),
            };
            let stopping = gauge.stop.load(Ordering::Relaxed);
            let stop = button(
                "an-tapes-files-stop",
                t!("analytics.ticks.sum.stop").to_string(),
            )
            .disabled(stopping)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some((gauge, _)) = &this.files().job {
                    gauge.stop();
                }
                cx.notify();
            }));
            let row = row.child(t!(key, n = n, m = m).to_string());
            let row = row.child(stop.render()).children(missed);
            return Some(row.into_any_element());
        }
        let told = files.told.as_ref()?;
        let shown = told.path.clone().map(|path| {
            button("an-tapes-files-show", t!("backtest_files.show").to_string())
                .on_click(move |_, _, app| app.reveal_path(&path))
                .render()
        });
        let row = row
            .when(told.bad, |el| el.text_color(moon(p.amber)))
            .child(div().min_w_0().child(told.text.clone()))
            .when(!told.more.is_empty(), |el| {
                // Short enough to be read here, and whole on hover.
                let mut lines = told.more.lines();
                let mut first = lines.next().unwrap_or_default().to_string();
                let more = lines.count();
                if more > 0 {
                    first = format!("{first} (+{more})");
                }
                el.child(div().min_w_0().text_color(moon(p.amber)).child(first))
                    .tooltip(crate::panels::common::text_tooltip(told.more.clone()))
            })
            .children(shown)
            .children(missed)
            .child(div().flex_1())
            .child(
                button("an-tapes-files-close", "✕".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hush_files();
                        cx.notify();
                    }))
                    .render(),
            );
        Some(row.into_any_element())
    }
}

#[cfg(test)]
mod tests;
