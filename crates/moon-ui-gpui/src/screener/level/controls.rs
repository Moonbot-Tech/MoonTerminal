//! What the Levels tab draws around its cells: the row of choices over the grid, what stands in
//! place of an empty grid, and the tab's section of the window's gear popup.

use gpui::*;
use moon_core::config::auto_figures::TfSource;
use moon_core::util::fmt;
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonCheckbox, MoonDropdown, MoonMenuItem,
    MoonPalette, MoonProgress, MoonSegmentItem, MoonSegmentedControl, h_flex, v_flex,
};
use rust_i18n::t;

use super::LevelView;
use super::prefs::{
    CellTf, Grid, MIN_VOLUMES, Prefs, SortBy, store_exchange, store_grid, store_sort,
    store_timeframe,
};
use crate::chart_tabs::seg_row;
use crate::design;
use crate::panels::{popup_group, tf_source_label};
use crate::screener::tabs::ScreenerTab;
use crate::screener::window::{ScreenerWindow, WindowPopup};

/// Design-unit gap between the cells, and around the grid.
const GRID_GAP: f32 = 4.0;
/// Design-unit bounds of a dropdown's button and of its menu.
const TRIGGER_W: (f32, f32) = (60.0, 260.0);
const MENU_W: (f32, f32) = (120.0, 420.0);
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

    /// The row over the grid. In a narrow window it wraps onto a second line.
    pub(super) fn controls(&self, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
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
                "screener-level-volume",
                t!("screener.level.min_volume").to_string(),
                volume_text(prefs.min_volume),
                volumes,
                cx,
            ))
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
        let gap = design::ui_px(cx, GRID_GAP);
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .p(gap)
            .gap(gap)
            .children(self.cells.chunks(self.grid.cols()).map(|row| {
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .gap(gap)
                    .children(row.iter().map(|cell| {
                        div().flex_1().min_w_0().h_full().child(
                            AnyView::from(cell.clone())
                                .cached(StyleRefinement::default().size_full()),
                        )
                    }))
            }))
            .into_any_element()
    }

    /// What an empty grid says.
    fn nothing(&self, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let waits = self.waits();
        let text = if self.exchanges.is_empty() {
            t!("screener.level.no_exchanges")
        } else if waits {
            t!("screener.level.scanning")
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

impl ScreenerWindow {
    /// The gear's "Levels" section: what is set once rather than while looking.
    ///
    /// Args:
    ///     content_w: Design-unit width inside the section's frame.
    pub(in crate::screener) fn level_section(
        &self,
        content_w: f32,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let prefs = Prefs::saved(&self.backend.read(cx).layout);
        let grid_view = cx.entity();
        let volume_view = cx.entity();
        popup_group("screener-settings-level", ScreenerTab::Level.caption())
            .child(seg_row(
                "screener-level-grid".to_string(),
                t!("screener.level.grid").to_string(),
                Grid::ALL
                    .iter()
                    .map(|grid| (grid.key(), *grid == prefs.grid))
                    .collect(),
                content_w / Grid::ALL.len() as f32,
                p,
                cx,
                move |ix, app| {
                    let Some(grid) = Grid::ALL.get(ix).copied() else {
                        return;
                    };
                    grid_view.update(app, |this, cx| {
                        this.edit_settings(
                            |layout| {
                                store_grid(layout.screener_levels.get_or_insert_default(), grid);
                            },
                            cx,
                        );
                    });
                },
            ))
            .child(
                MoonCheckbox::new("screener-level-volume-bars")
                    .label(t!("screener.level.volume_bars").to_string())
                    .checked(prefs.volume_bars)
                    .on_change(move |on: &bool, _window, app| {
                        let on = Some(*on);
                        volume_view.update(app, |this, cx| {
                            this.edit_settings(
                                |layout| {
                                    layout.screener_levels.get_or_insert_default().volume_bars = on;
                                },
                                cx,
                            );
                        });
                    }),
            )
            .child(
                h_flex().child(
                    MoonButton::new("screener-level-figures")
                        .label(t!("screener.level.figures").to_string())
                        .variant(MoonButtonVariant::Soft)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_popup(Some(WindowPopup::Figures), cx);
                        }))
                        .render(),
                ),
            )
    }
}
