//! The question a mark ends in: what the piece is and what of it the terminal has, and two things to
//! do with it, a file for Moonbot's BackTest or a saved set of the tuner's Backtest page.
//!
//! The trades are looked up once, when the card opens, and are kept: what it counted is what goes
//! into the file, though the core's ring has moved on by then. Everything that blocks is off the UI
//! thread, and what was begun is carried through even when the card is closed meanwhile.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ai::mcp::SetsChange;
use moon_core::config::paths;
use moon_core::db::backtest_sets::{self as sets, SetHead, SetMarket};
use moon_core::db::tuner::ticks::tapes::worth_of;
use moon_core::market::live_cut::{AddError, LEAST_PRINTS, LiveCut, Piece};
use moon_core::market::share::{self, Save, SaveError, Saved, Stretch, To};
use moon_core::market::trade_replay::trade_cache;
use moon_core::market::trade_replay::venue_caps::TickValue;
use moon_core::market::{MarketDataSource, ReplayAddress};
use moon_core::session::CoreId;
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonDropdown, MoonMenuItem, MoonPalette,
    MoonWindowExt as _, h_flex, v_flex,
};
use rust_i18n::t;

use super::file;
use crate::Backend;
use crate::backend::tape_download::words::exchange_name;
use crate::chartdx::axes::display_zone;
use crate::chartdx::ruler::duration_text;
use crate::design::{self, moon};
use crate::persistence::with_ending;
use crate::problem_report::covers;

/// Less of a piece missing than this is not told: the last trade before the live edge is always a
/// moment old.
const TELL_MISSING_MS: i64 = 1_000;

/// What is known of the marked piece.
enum Stage {
    Looking,
    /// It cannot be told, and why.
    Unknown(String),
    Known(Arc<LiveCut>),
}

/// What came of the last thing that was asked for.
struct Told {
    text: String,
    /// What was left out and why, a line each.
    more: String,
    bad: bool,
    /// The file that was written.
    path: Option<PathBuf>,
}

impl Told {
    fn good(text: String) -> Self {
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
            ..Self::good(text)
        }
    }
}

pub(super) struct CutCard {
    backend: Entity<Backend>,
    core: CoreId,
    /// What is marked, as it is shown: the coin with its exchange, and the time.
    title: String,
    when: String,
    /// The marked time, both ends included, Unix ms.
    span: (i64, i64),
    stage: Stage,
    /// The collections there are.
    sets: Vec<SetHead>,
    at_work: bool,
    told: Option<Told>,
}

/// A moment as the chart's own axis tells it.
fn moment(ms: i64, format: &str) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|at| at.to_zoned(display_zone()).strftime(format).to_string())
        .unwrap_or_default()
}

/// How long a stretch is; under a second it is told in milliseconds.
fn length(ms: i64) -> String {
    duration_text(ms as f64)
}

/// Ask what is to become of a marked stretch.
///
/// Args:
///     at: The chart's core and market.
///     span: Both ends included, Unix ms.
///
/// Returns:
///     The card: it is let go of when the question is closed.
pub(super) fn open(
    backend: &Entity<Backend>,
    (core, market): (CoreId, String),
    span: (i64, i64),
    window: &mut Window,
    cx: &mut App,
) -> Entity<CutCard> {
    let backend = backend.clone();
    let card = cx.new(|cx| CutCard::new(backend, core, market, span, cx));
    let shown = card.clone();
    window.open_unique_moon_dialog("chart-cut", cx, move |dialog, _window, cx| {
        let p = MoonPalette::active(cx);
        let facet = design::is_facet(cx);
        let shown = shown.clone();
        dialog
            .w(design::font_w_px(cx, 440.0))
            .close_button(true)
            .overlay(true)
            .overlay_closable(true)
            .when(!facet, |dialog| {
                dialog.bg(moon(p.shell_high)).border_color(moon(p.border))
            })
            .rounded(design::r_container(cx))
            .text_color(moon(p.text))
            .header(
                div()
                    .w_full()
                    .py_2()
                    .border_b_1()
                    .border_color(moon(p.border))
                    .when(facet, |el| {
                        design::facet_bottom_rule(
                            el,
                            design::facet_ink(p, design::FACET_PANEL_RULE),
                        )
                    })
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("chart_cut.title").to_string()),
            )
            .content(move |content, _window, _| content.child(shown.clone()))
    });
    card
}

/// Why the piece did not get into a file.
enum NoFile {
    Store(AddError),
    Save(SaveError),
}

/// Why it did not get into a set.
enum NoSet {
    Store(AddError),
    Sets(anyhow::Error),
}

/// The store did not take the prints.
fn not_stored(cause: &AddError) -> Told {
    Told::bad(match cause {
        AddError::NoRoom => t!("chart_cut.no_room").to_string(),
        AddError::Failed(_) | AddError::Gone => {
            t!("backtest_files.why.store", cause = cause).to_string()
        }
    })
}

fn stretch_of(cut: &LiveCut, piece: &Piece) -> Stretch {
    Stretch {
        exchange: cut.exchange.clone(),
        market: cut.market.clone(),
        from_ms: piece.from_ms,
        to_ms: piece.to_ms,
    }
}

/// Put the prints into the store and write its playable pieces into a file off it.
fn write(
    cut: &LiveCut,
    name: &str,
    path: &Path,
    core: CoreId,
    btc: Option<String>,
    source: &MarketDataSource,
) -> Result<Saved, NoFile> {
    let stores = file::stores(source).ok_or(NoFile::Store(AddError::Gone))?;
    // Nothing is cleaned off the store until the file is written.
    let _hold = cut.file(&stores.trades).map_err(NoFile::Store)?;
    let stretches: Vec<Stretch> = (cut.playable())
        .map(|piece| stretch_of(cut, piece))
        .collect();
    let told = source.replay_tick_value(core, &cut.market);
    let worth = worth_of(&cut.exchange, &cut.market, told).unwrap_or(TickValue::Unknown);
    let save = Save {
        name,
        stretches: &stretches,
        worth: &|_| worth,
        btc: &|_| btc.clone(),
    };
    share::save(&save, To::File(path), &stores, &|_| true).map_err(NoFile::Save)
}

/// Put the prints into the store and the pieces into a collection, or into a new one of this name.
///
/// Returns:
///     The collection's id, and whether it had all of it before.
fn collect(cut: &LiveCut, into: &Result<i64, String>) -> Result<(i64, bool), NoSet> {
    let trades = trade_cache::handle().ok_or(NoSet::Store(AddError::Gone))?;
    // From the prints' coming until a saved set names them nothing else keeps them.
    let _hold = cut.file(&trades).map_err(NoSet::Store)?;
    let of: Vec<sets::Stretch> = (cut.pieces.iter())
        .map(|piece| sets::Stretch {
            at: SetMarket {
                exchange: cut.exchange.clone(),
                market: cut.market.clone(),
            },
            from_ms: piece.from_ms,
            to_ms: piece.to_ms,
        })
        .collect();
    let (id, added) = match into {
        Err(name) => sets::add_collection(name, &of).map_err(NoSet::Sets)?,
        Ok(id) => {
            let added = sets::add(*id, &of).map_err(NoSet::Sets)?;
            let gone = || NoSet::Sets(anyhow::anyhow!("no collection {id} to add to"));
            (*id, added.ok_or_else(gone)?)
        }
    };
    Ok((id, added.stretches == 0))
}

/// The collections there are; none where they cannot be read, which adding to one will tell.
fn collections() -> Vec<SetHead> {
    let mut heads = sets::heads().unwrap_or_else(|error| {
        log::warn!("chart cut: the saved sets cannot be read: {error:#}");
        Vec::new()
    });
    heads.retain(|head| head.rule.is_none());
    heads
}

/// What is amiss with a piece, a line each: what is missing of it, and what Moonbot will not play.
fn troubles(cut: &LiveCut, span: (i64, i64)) -> Vec<String> {
    let (parts, held_ms) = (cut.pieces.len(), cut.held_ms());
    if parts == 0 {
        return vec![t!("chart_cut.none").to_string()];
    }
    let mut out = Vec::new();
    let missing_ms = span.1 - span.0 + 1 - held_ms;
    if parts > 1 {
        let held = length(held_ms);
        out.push(t!("chart_cut.gap", n = parts, held = held).to_string());
    } else if missing_ms >= TELL_MISSING_MS {
        out.push(t!("chart_cut.part", held = length(held_ms)).to_string());
    }
    match parts - cut.playable().count() {
        0 => {}
        few if few == parts => {
            out.push(t!("chart_cut.few", least = LEAST_PRINTS).to_string());
        }
        few => {
            let text = t!("chart_cut.some_few", least = LEAST_PRINTS, n = few);
            out.push(text.to_string());
        }
    }
    out
}

impl CutCard {
    fn new(
        backend: Entity<Backend>,
        core: CoreId,
        market: String,
        span: (i64, i64),
        cx: &mut Context<Self>,
    ) -> Self {
        let source = backend.read(cx).session.market_source();
        let label = source.market_label(core, &market);
        let coin = match label.display_coin() {
            "" => market.clone(),
            coin => coin.to_string(),
        };
        // The day is told once when both ends are of it.
        let day = |ms| moment(ms, "%d.%m");
        let end = match day(span.0) == day(span.1) {
            true => moment(span.1, "%H:%M:%S"),
            false => moment(span.1, "%d.%m %H:%M:%S"),
        };
        let from = moment(span.0, "%d.%m %H:%M:%S");
        let mut card = Self {
            core,
            title: coin.clone(),
            when: format!("{from} – {end} · {}", length(span.1 - span.0)),
            span,
            stage: Stage::Looking,
            sets: Vec::new(),
            at_work: false,
            told: None,
            backend,
        };
        match source.replay_address(core) {
            Ok(address) => {
                card.title = format!("{coin} · {}", exchange_name(&address.exchange_key));
                card.look(address, market, cx);
            }
            Err(_) => card.stage = Stage::Unknown(t!("chart_cut.no_core").to_string()),
        }
        card
    }

    /// Look at what the terminal has of the piece.
    fn look(&mut self, address: ReplayAddress, market: String, cx: &mut Context<Self>) {
        let span = self.span;
        cx.spawn(async move |this, cx| {
            let looked = cx
                .background_spawn(async move {
                    let trades = trade_cache::handle();
                    let cut =
                        trades.and_then(|trades| LiveCut::take(&address, &market, span, &trades));
                    (cut, collections())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (cut, sets) = looked;
                this.sets = sets;
                this.stage = match cut {
                    Some(cut) => Stage::Known(Arc::new(cut)),
                    None => Stage::Unknown(t!("backtest_files.no_store").to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn cut(&self) -> Option<&Arc<LiveCut>> {
        match &self.stage {
            Stage::Known(cut) => Some(cut),
            Stage::Looking | Stage::Unknown(_) => None,
        }
    }

    /// Ask where to and write the file.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(cut) = self.cut().cloned() else {
            return;
        };
        let stretches: Vec<Stretch> = (cut.playable())
            .map(|piece| stretch_of(&cut, piece))
            .collect();
        // Several pieces are one archive, which goes by the coin.
        let name = self.title.clone();
        let offered = file::offered(&name, &stretches);
        let chosen = cx.prompt_for_new_path(
            &paths::preset_export_home().unwrap_or_default(),
            Some(&offered),
        );
        let core = self.core;
        self.at_work = true;
        cx.notify();
        let backend = self.backend.clone();
        let (source, btc) = {
            let backend = backend.read(cx);
            let source = backend.session.market_source();
            let server = backend.config.servers.iter().find(|of| of.id == core);
            let btc = server.and_then(|of| source.resolve_market(core, &of.market, "BTC"));
            (source, btc)
        };
        cx.spawn(async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => with_ending(path, &offered, Path::exists),
                // Nothing was chosen.
                Ok(Ok(None)) | Err(_) => return finish(&this, None, cx),
                Ok(Err(error)) => {
                    let text = t!("backtest_files.dialog_failed", error = error).to_string();
                    return finish(&this, Some(Told::bad(text)), cx);
                }
            };
            let written = cx
                .background_spawn(async move { write(&cut, &name, &path, core, btc, &source) })
                .await;
            let told = match written {
                Ok(saved) => {
                    let (text, more) = file::saved(&saved);
                    Told {
                        more,
                        path: Some(saved.path),
                        ..Told::good(text)
                    }
                }
                Err(NoFile::Store(cause)) => not_stored(&cause),
                Err(NoFile::Save(cause)) => {
                    let (text, more) = file::unsaved(&cause);
                    Told {
                        more,
                        ..Told::bad(text)
                    }
                }
            };
            cx.update(|cx| tapes_came(&backend, Vec::new(), cx));
            finish(&this, Some(told), cx);
        })
        .detach();
    }

    /// Put the piece into a collection, or into a new one.
    fn keep(&mut self, into: Option<SetHead>, cx: &mut Context<Self>) {
        let Some(cut) = self.cut().cloned() else {
            return;
        };
        self.at_work = true;
        cx.notify();
        let (into, name) = match into {
            Some(head) => (Ok(head.id), head.name),
            None => {
                let now = moment(moon_core::util::now_unix_ms_i64(), "%d.%m, %H:%M");
                let name = t!("analytics.backtest.sets.new_collection", time = now).to_string();
                (Err(name.clone()), name)
            }
        };
        let backend = self.backend.clone();
        cx.spawn(async move |this, cx| {
            let kept = cx
                .background_spawn(async move { (collect(&cut, &into), collections()) })
                .await;
            let (kept, sets) = kept;
            let (told, changed) = match kept {
                Ok((id, had)) => {
                    let key = match had {
                        true => "chart_cut.kept_already",
                        false => "chart_cut.kept",
                    };
                    (Told::good(t!(key, name = name).to_string()), vec![id])
                }
                Err(NoSet::Store(cause)) => (not_stored(&cause), Vec::new()),
                Err(NoSet::Sets(cause)) => {
                    let error = format!("{cause:#}");
                    let text = t!("analytics.backtest.sets.failed", error = error).to_string();
                    (Told::bad(text), Vec::new())
                }
            };
            cx.update(|cx| tapes_came(&backend, changed, cx));
            let _ = this.update(cx, |this, _| this.sets = sets);
            finish(&this, Some(told), cx);
        })
        .detach();
    }

    /// The button that puts the piece into a set: a new one, or one of those there are.
    fn set_menu(&self, disabled: bool, cx: &Context<Self>) -> AnyElement {
        let label = t!("chart_cut.into_set").to_string();
        if disabled {
            return MoonButton::new("chart-cut-set")
                .variant(MoonButtonVariant::Blue)
                .size(MoonButtonSize::density(cx))
                .mono(false)
                .label(label)
                .disabled(true)
                .render()
                .into_any_element();
        }
        let item = |key: SharedString, name: String, into: Option<SetHead>| {
            let card = cx.entity().downgrade();
            MoonMenuItem::with_key(key, name).on_click(move |_, _, app| {
                let _ = card.update(app, |this, cx| this.keep(into.clone(), cx));
            })
        };
        let new = t!("chart_cut.new_set").to_string();
        let mut items = vec![item("new".into(), new, None)];
        if !self.sets.is_empty() {
            items.push(MoonMenuItem::separator());
        }
        items.extend((self.sets.iter()).map(|head| {
            let key = format!("set-{}", head.id);
            item(key.into(), head.name.clone(), Some(head.clone()))
        }));
        MoonDropdown::new("chart-cut-set")
            .label(label)
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Blue)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(180.0, 560.0)
            .items(items)
            .into_any_element()
    }

    /// What came of the last thing asked for, with the way to the file.
    fn told_line(&self, p: MoonPalette, cx: &Context<Self>) -> Option<AnyElement> {
        let told = self.told.as_ref()?;
        let show = told.path.clone().map(|path| {
            MoonButton::new("chart-cut-show")
                .variant(MoonButtonVariant::Soft)
                .mono(false)
                .label(t!("backtest_files.show").to_string())
                .on_click(move |_, _, app| app.reveal_path(&path))
                .render()
        });
        let ink = if told.bad { p.amber } else { p.green };
        let row = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .child(
                div()
                    .min_w_0()
                    .text_color(moon(ink))
                    .child(covers::covered_whole(told.text.clone())),
            )
            .children(show);
        let more = (!told.more.is_empty()).then(|| {
            div()
                .w_full()
                .whitespace_normal()
                .text_color(moon(p.amber))
                .child(told.more.clone())
        });
        Some(
            v_flex()
                .w_full()
                .child(row)
                .children(more)
                .into_any_element(),
        )
    }
}

/// The work is over: tell what came of it, if anything did. The card may be closed by now, so what
/// went wrong is logged too.
fn finish(card: &WeakEntity<CutCard>, told: Option<Told>, cx: &mut AsyncApp) {
    if let Some(told) = told.as_ref().filter(|told| told.bad) {
        log::warn!("chart cut: {} {}", told.text, told.more);
    }
    let _ = card.update(cx, |card, cx| {
        card.at_work = false;
        card.told = told.or(card.told.take());
        cx.notify();
    });
}

/// Tell whoever shows the sets and the tapes that some have come.
fn tapes_came(backend: &Entity<Backend>, sets: Vec<i64>, cx: &mut App) {
    let downloads = backend.read(cx).tape_download.clone();
    let change = SetsChange {
        sets,
        tapes: true,
        ..SetsChange::default()
    };
    downloads.update(cx, |of, cx| of.changed_outside(change, cx));
}

impl Render for CutCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let line = |text: String, ink: u32| {
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .text_color(moon(ink))
                .child(text)
        };
        let (count, troubles) = match &self.stage {
            Stage::Looking => (t!("chart_cut.looking").to_string(), Vec::new()),
            Stage::Unknown(why) => (String::new(), vec![why.clone()]),
            Stage::Known(cut) => {
                let n = moon_core::util::fmt::group_thousands(&cut.prints().to_string());
                let count = match cut.prints() {
                    0 => String::new(),
                    _ => t!("chart_cut.trades", n = n).to_string(),
                };
                (count, troubles(cut, self.span))
            }
        };
        let cut = self.cut();
        let no_file = self.at_work || cut.is_none_or(|cut| cut.playable().next().is_none());
        let no_set = self.at_work || cut.is_none_or(|cut| cut.pieces.is_empty());
        let footer = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(design::ui_px(cx, 8.0))
            .pt(design::ui_px(cx, 8.0))
            .border_t_1()
            .border_color(moon(p.border))
            .child(
                MoonButton::new("chart-cut-file")
                    .variant(MoonButtonVariant::Soft)
                    .size(MoonButtonSize::density(cx))
                    .mono(false)
                    .label(t!("backtest_files.save").to_string())
                    .tooltip(t!("chart_cut.file_tip").to_string())
                    .disabled(no_file)
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                    .render(),
            )
            .child(self.set_menu(no_set, cx));
        v_flex()
            .debug_selector(|| "chart-cut-card".into())
            .w_full()
            .gap(design::ui_px(cx, 6.0))
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .gap(design::ui_px(cx, 8.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(covers::covered_whole(self.title.clone())),
                    )
                    .child(
                        div()
                            .font_family(design::mono())
                            .text_color(moon(p.text_soft))
                            .child(self.when.clone()),
                    ),
            )
            .children((!count.is_empty()).then(|| line(count, p.text)))
            .children(troubles.into_iter().map(|text| line(text, p.amber)))
            .children(self.at_work.then(|| {
                let text = t!("chart_cut.at_work").to_string();
                line(text, p.text_muted)
            }))
            .children(self.told_line(p, cx))
            .child(footer)
    }
}
