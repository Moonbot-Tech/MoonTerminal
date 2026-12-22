//! What the Levels tab draws around its cells: the row of its settings over the grid, and what
//! stands in place of an empty grid.

use gpui::*;
use moon_chart::auto_figures::scan::Sought;
use moon_core::config::auto_figures::{AutoFigurePreset, TfSource};
use moon_core::util::fmt;
use moon_ui::{
    MoonButtonSize, MoonButtonVariant, MoonCheckbox, MoonDropdown, MoonInput, MoonMenuItem,
    MoonPalette, MoonProgress, MoonSegmentItem, MoonSegmentedControl, h_flex, v_flex,
};
use rust_i18n::t;

use super::LevelView;
use super::cell::LevelCell;
use super::prefs::{
    CellTf, EVENTS, Grid, MIN_VOLUMES, SortBy, store_event, store_exchange, store_grid, store_sort,
    store_timeframe,
};
use crate::chart_tabs::auto_figures_popup::{
    PICK_GLYPH, auto_figures_button, auto_figures_popup_host,
};
use crate::chartdx::auto_figures_sync::caption::event_key;
use crate::design;
use crate::panels::common::text_tooltip;
use crate::panels::tf_source_label;

/// Design-unit gap between the cells, and around the grid.
const GRID_GAP: f32 = 4.0;
/// Design-unit bounds of a dropdown's button and of its menu.
const TRIGGER_W: (f32, f32) = (60.0, 260.0);
const MENU_W: (f32, f32) = (120.0, 420.0);
/// Design-unit width of the box for a number of coins.
const COINS_W: f32 = 44.0;
/// Design-unit width of the progress bar over an empty grid.
const PROGRESS_W: f32 = 240.0;

/// One entry of a choice: its caption, whether it is the one picked, and what picking it does.
type Entry = (
    String,
    bool,
    Box<dyn Fn(&mut LevelView, &mut Context<LevelView>)>,
);

/// A turnover floor as the list prints it.
fn volume_text(volume: f64) -> String {
    match volume > 0.0 {
        true => format!("≥ ${}", fmt::short(volume, fmt::Form::Label)),
        false => t!("screener.level.any_volume").to_string(),
    }
}

/// An entry of the "Event" list, in the words the lines are captioned with.
fn event_text(event: Option<Sought>) -> String {
    match event {
        Some(event) => t!(event_key(event.event())).to_string(),
        None => t!("screener.level.any_event").to_string(),
    }
}

/// `cells` in rows of `cols`, filling what is left of the page. The views are cached: a page that
/// repaints for a reason of its own costs them nothing.
pub(super) fn grid_of(cells: &[Entity<LevelCell>], cols: usize, cx: &App) -> Div {
    let gap = design::ui_px(cx, GRID_GAP);
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .p(gap)
        .gap(gap)
        .children(cells.chunks(cols).map(|row| {
            h_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .gap(gap)
                .children(row.iter().map(|cell| {
                    div().flex_1().min_w_0().h_full().child(
                        AnyView::from(cell.clone()).cached(StyleRefinement::default().size_full()),
                    )
                }))
        }))
}

impl LevelView {
    /// A dropdown that reads `title: picked`.
    fn choice(
        &self,
        id: &'static str,
        title: String,
        picked: String,
        entries: Vec<Entry>,
        cx: &Context<Self>,
    ) -> MoonDropdown {
        let mut menu = MoonDropdown::new(id)
            .label(format!("{title}: {picked}"))
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_trigger_width(TRIGGER_W.0, TRIGGER_W.1)
            .fit_menu_width(MENU_W.0, MENU_W.1);
        for (ix, (caption, selected, pick)) in entries.into_iter().enumerate() {
            let view = cx.entity();
            menu = menu.item(
                MoonMenuItem::with_key(format!("{id}-{ix}"), caption)
                    .checked(selected)
                    .selected(selected)
                    .on_click(move |_, _, app| view.update(app, |this, cx| pick(this, cx))),
            );
        }
        menu
    }

    /// The row over the grid. In a narrow window it wraps.
    ///
    /// It reads no `Backend`, the auto-figures popup included (`super::figures`).
    pub(super) fn controls(&self, p: MoonPalette, cx: &mut Context<Self>) -> AnyElement {
        let prefs = &self.prefs;
        let all = t!("screener.level.all_exchanges").to_string();
        let picked = self
            .exchanges
            .iter()
            .find(|e| prefs.exchange.as_ref() == Some(&e.key));
        let mut exchanges: Vec<Entry> = vec![(
            all.clone(),
            prefs.exchange.is_none(),
            Box::new(|this, cx| this.choose(|levels| store_exchange(levels, None), cx)),
        )];
        exchanges.extend(self.exchanges.iter().map(|exchange| -> Entry {
            let key = exchange.key.clone();
            (
                exchange.label.to_string(),
                prefs.exchange.as_ref() == Some(&exchange.key),
                Box::new(move |this, cx| {
                    let key = key.clone();
                    this.choose(|levels| store_exchange(levels, Some(key)), cx);
                }),
            )
        }));
        let exchange_caption = match (&prefs.exchange, picked) {
            (None, _) => all,
            (Some(_), Some(exchange)) => exchange.label.to_string(),
            (Some(_), None) => t!("screener.level.exchange_away").to_string(),
        };
        let sorts = SortBy::ALL
            .into_iter()
            .map(|sort| -> Entry {
                (
                    t!(sort.label_key()).to_string(),
                    sort == prefs.sort,
                    Box::new(move |this, cx| this.choose(|levels| store_sort(levels, sort), cx)),
                )
            })
            .collect();
        let events = EVENTS
            .into_iter()
            .map(|event| -> Entry {
                (
                    event_text(event),
                    event == prefs.event,
                    Box::new(move |this, cx| this.choose(|levels| store_event(levels, event), cx)),
                )
            })
            .collect();
        let volumes = MIN_VOLUMES
            .into_iter()
            .map(|volume| -> Entry {
                (
                    volume_text(volume),
                    volume == prefs.min_volume,
                    Box::new(move |this, cx| {
                        this.choose(|levels| levels.min_volume = Some(volume), cx);
                    }),
                )
            })
            .collect();
        let grids = Grid::ALL
            .into_iter()
            .map(|grid| -> Entry {
                (
                    grid.key(),
                    grid == prefs.grid,
                    Box::new(move |this, cx| this.choose(|levels| store_grid(levels, grid), cx)),
                )
            })
            .collect();
        let volume_view = cx.entity();
        let volume_bars = MoonCheckbox::new("screener-level-volume-bars")
            .label(t!("screener.level.volume_bars").to_string())
            .checked(prefs.volume_bars)
            .on_change(move |on: &bool, _window, app| {
                let on = Some(*on);
                volume_view.update(app, |this, cx| {
                    this.choose(|levels| levels.volume_bars = on, cx);
                });
            });
        let figures = auto_figures_popup_host(
            self,
            "screener-level-af",
            auto_figures_button(
                "screener-level-figures",
                t!("screener.level.figures").to_string(),
                self.figures_popup.is_some(),
            ),
            cx,
        );
        h_flex()
            .flex_none()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .px(design::ui_px(cx, 8.0))
            .py(design::ui_px(cx, 5.0))
            .text_color(design::moon(p.text))
            .child(self.choice(
                "screener-level-exchange",
                t!("screener.level.exchange").to_string(),
                exchange_caption,
                exchanges,
                cx,
            ))
            .child(self.timeframes(cx))
            .child(self.choice(
                "screener-level-sort",
                t!("screener.level.sort").to_string(),
                t!(prefs.sort.label_key()).to_string(),
                sorts,
                cx,
            ))
            .child(self.choice(
                "screener-level-event",
                t!("screener.level.event").to_string(),
                event_text(prefs.event),
                events,
                cx,
            ))
            .child(self.choice(
                "screener-level-volume",
                t!("screener.level.min_volume").to_string(),
                volume_text(prefs.min_volume),
                volumes,
                cx,
            ))
            .child(
                h_flex()
                    .id("screener-level-volatile")
                    .flex_none()
                    .items_center()
                    .gap(design::ui_px(cx, 4.0))
                    .tooltip(text_tooltip(
                        t!("screener.level.most_volatile_tip").to_string(),
                    ))
                    .child(t!("screener.level.most_volatile").to_string())
                    .child(
                        div().w(design::font_w_px(cx, COINS_W)).child(
                            MoonInput::new("screener-level-volatile-coins")
                                .state(&self.coins_input)
                                .size(design::INPUT_SIZE),
                        ),
                    ),
            )
            .child(self.choice(
                "screener-level-grid",
                t!("screener.level.grid").to_string(),
                prefs.grid.key(),
                grids,
                cx,
            ))
            .child(volume_bars)
            .child(figures)
            .into_any_element()
    }

    /// Whether any row of the list can find what coins are picked by now.
    fn has_picking_row(&self) -> bool {
        self.rows.values().any(|rows| rows.has_picking())
    }

    /// The line over the grid that says why its coins are not the ones near a level. Coins picked by
    /// an event are not there at all then, and the empty grid says why ([`Self::nothing`]).
    pub(super) fn nothing_to_pick_by(&self, p: MoonPalette, cx: &Context<Self>) -> Option<Div> {
        let by_level = self.prefs.sort == SortBy::Level && self.prefs.event.is_none();
        (by_level && !self.has_picking_row()).then(|| {
            div()
                .flex_none()
                .w_full()
                .px(design::ui_px(cx, 8.0))
                .pb(design::ui_px(cx, 5.0))
                .text_color(design::moon(p.orange))
                .child(t!("screener.level.no_rows", mark = PICK_GLYPH).to_string())
        })
    }

    /// The timeframe, one press away: it is the choice a trader changes while he looks.
    fn timeframes(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let items = CellTf::ALL.into_iter().map(|tf| {
            let source = match tf {
                CellTf::Auto => TfSource::Auto,
                CellTf::One(tf) => TfSource::Fixed(tf),
            };
            MoonSegmentItem::new("", tf_source_label(source))
                .fit_width(cx, 34.0, 90.0)
                .selected(tf == self.prefs.tf)
        });
        div().flex_none().child(
            MoonSegmentedControl::new("screener-level-tf")
                .items(items)
                .on_click(move |ix, _, _, app| {
                    if let Some(tf) = CellTf::ALL.get(ix).copied() {
                        view.update(app, |this, cx| {
                            this.choose(|levels| store_timeframe(levels, tf), cx);
                        });
                    }
                })
                .render(),
        )
    }

    /// The grid, or why there is none.
    pub(super) fn body(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        if self.ranking.order.is_empty() {
            return self.nothing(p, cx).into_any_element();
        }
        grid_of(&self.cells, self.grid.cols(), cx).into_any_element()
    }

    /// What an empty grid says.
    fn nothing(&self, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let waits = self.waits();
        let text = if self.exchanges.is_empty() {
            t!("screener.level.no_exchanges")
        } else if waits {
            t!("screener.level.scanning")
        } else if let Some(event) = self.prefs.event.filter(|_| self.ranking.has_offers()) {
            let named = event_text(Some(event));
            match event {
                _ if self.has_picking_row() => match self.ranking.has_history() {
                    true => t!("screener.level.event_nowhere", event = named),
                    false => t!("screener.level.event_no_history", event = named),
                },
                // A row of its own kind, which is not among the shipped ones.
                Sought::Squeeze => {
                    let row = t!(AutoFigurePreset::Squeeze.locale_key());
                    t!("screener.level.event_no_kind", row = row, mark = PICK_GLYPH)
                }
                Sought::Breakout | Sought::FalseBreak => {
                    t!(
                        "screener.level.event_no_rows",
                        event = named,
                        mark = PICK_GLYPH
                    )
                }
            }
        } else {
            t!("screener.level.nothing")
        };
        let share = self
            .progress
            .map_or(0.0, |(done, total)| done as f32 / total.max(1) as f32);
        v_flex()
            .flex_1()
            .w_full()
            .items_center()
            .justify_center()
            .gap(design::ui_px(cx, 8.0))
            .p(design::ui_px(cx, 16.0))
            .text_color(design::moon(p.text_muted))
            .child(div().text_center().child(text.to_string()))
            .children(waits.then(|| {
                div().w(design::ui_px(cx, PROGRESS_W)).child(
                    MoonProgress::new("screener-level-progress")
                        .value(share * 100.0)
                        .render(),
                )
            }))
    }
}
