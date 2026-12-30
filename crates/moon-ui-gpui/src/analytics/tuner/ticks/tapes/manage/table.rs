//! The table of the sets, and the line over it: what is on the disk, and whose.

use crate::problem_report::covers;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::TableSortPreference;
use moon_core::market::tape_weights::{Figures, Snapshot, TAPE_WEIGHTS, Work, is_rewriting};
use moon_core::market::trade_replay::trade_cache::TrimProgress;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonContextMenuWindowExt as _, MoonDataCell, MoonDataRow,
    MoonDataTable, MoonDataTableColumn, MoonDataTableState, MoonInput, MoonInputEvent,
    MoonInputState, MoonPalette, MoonTone, MoonVirtualListScrollHandle, h_flex,
};
use rust_i18n::t;

use super::super::super::axis::TicksAxis;
use super::super::sets::Chosen;
use super::super::sets_panel::{Naming, set_icon};
use super::lines::{Col, Line, laid};
use super::words;
use crate::Backend;
use crate::analytics::AnalyticsView;
use crate::analytics::tuner::layout;
use crate::design::{self, moon};
use crate::persistence::table_persist;

/// The table's base id, and the one its layout is kept under: Analytics is a window of its own.
const TABLE_ID: &str = "an-tapes-manage-table";

/// The narrowest page all the columns stand on, font-scaled px.
const ALL_FROM_W: f32 = 620.0;

/// How many rows the table shows before it scrolls, and the fewest it leaves room for.
const ROWS_MAX: usize = 9;
const ROWS_MIN: usize = 4;

/// How far a set stands in from the one it was cut out of, UI-scaled px.
const LEVEL_W: f32 = 14.0;

/// What the table keeps between two paints.
pub(super) struct SetsTable {
    /// Where it is scrolled to: the chosen row moves by keys, and a new one may land under the edge.
    scroll: MoonVirtualListScrollHandle,
    state: Entity<MoonDataTableState>,
    search: Entity<MoonInputState>,
    sort: (Col, bool),
}

/// The order the table begins with: the heaviest first.
const USUAL: (Col, bool) = (Col::Bytes, false);

impl SetsTable {
    /// As it was left the last time.
    fn restored(
        kept: &Entity<Backend>,
        window: &mut Window,
        cx: &mut Context<AnalyticsView>,
    ) -> Self {
        let id = table_persist::ctx_id(TABLE_ID, true);
        let kept = kept.read(cx);
        let saved = table_persist::saved_sort(kept, &id);
        let sort = saved.and_then(|sort| Some((Col::from_key(&sort.column)?, sort.ascending)));
        let sort = sort.unwrap_or(USUAL);
        let widths = table_persist::saved(kept, &id);
        let state = cx.new(|_| {
            let mut state = MoonDataTableState::new();
            state.column_widths = widths;
            state.set_sort(sort.0.key(), sort.1);
            state
        });
        cx.observe(&state, move |this, state, cx| {
            table_persist::persist(&this.backend, &id, &state, cx);
        })
        .detach();
        let search = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(&search, |_, _, ev: &MoonInputEvent, cx| {
            if matches!(ev, MoonInputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            scroll: MoonVirtualListScrollHandle::new(),
            state,
            search,
            sort,
        }
    }
}

/// How a column stands in the table.
fn column(col: Col) -> MoonDataTableColumn {
    let (label, tip, width, least) = match col {
        Col::Name => ("name", None, 230.0, 120.0),
        Col::Coins => ("coins", Some("coins"), 62.0, 54.0),
        Col::Stretches => ("stretches", Some("coins"), 74.0, 62.0),
        Col::Held => ("held", Some("held"), 78.0, 66.0),
        Col::Bytes => ("bytes", Some("bytes"), 84.0, 72.0),
        Col::Freed => ("freed", Some("freed"), 96.0, 72.0),
        Col::Fives => ("fives", Some("fives"), 58.0, 48.0),
    };
    let key = format!("backtest_manage.col.{label}");
    let mut out = MoonDataTableColumn::new(col.key(), t!(&key).to_string(), width)
        .min_width(least)
        .sortable(true);
    if let Some(tip) = tip {
        let key = format!("backtest_manage.col_tip.{tip}");
        out = out.tooltip(t!(&key).to_string());
    }
    match col {
        Col::Name => out.fill(),
        _ => out.right(),
    }
}

/// What a cell says; `None` of the name, which is drawn.
fn cell_text(line: &Line, col: Col, counting: bool) -> String {
    let none = || "—".to_string();
    // What is being counted is no dash: that is of what holds nothing.
    let unknown = || match counting && !line.is_rule {
        true => "…".to_string(),
        false => none(),
    };
    let number = |n: Option<usize>| n.map_or_else(|| "…".into(), |n| n.to_string());
    match col {
        Col::Name => line.name.clone(),
        Col::Coins => number(line.coins),
        Col::Stretches => number(line.stretches),
        Col::Held => line.held_ms.map_or_else(none, words::length),
        // "All+" is no thing on the disk: nobody weighs it.
        Col::Bytes => line.bytes.map_or_else(
            || match line.of {
                Chosen::Whole => none(),
                _ => unknown(),
            },
            words::size,
        ),
        Col::Freed => line.freed.map_or_else(
            || match line.of {
                Chosen::Set(_) => unknown(),
                _ => none(),
            },
            words::size,
        ),
        Col::Fives => match line.fives {
            Some((whole, known)) if known > 0 => format!("{}%", whole * 100 / known),
            _ => none(),
        },
    }
}

impl AnalyticsView {
    /// The table's own state, made by the first paint.
    fn sets_table(&mut self, window: &mut Window, cx: &mut Context<Self>) -> &mut SetsTable {
        let table = match self.manage().table.take() {
            Some(table) => table,
            None => SetsTable::restored(&self.backend.clone(), window, cx),
        };
        self.manage().table.insert(table)
    }

    /// The sets as the table tells them.
    fn set_lines(&self, now: &Snapshot) -> Vec<Line> {
        let sets = &self.ticks[TicksAxis::Backtest].tapes.sets;
        let figures = now.figures.as_deref();
        let bare = |of: Chosen| Line {
            of,
            name: self.set_label(of),
            is_rule: false,
            from: None,
            coins: sets.sizes.get(&of).map(|size| size.coins),
            stretches: sets.sizes.get(&of).map(|size| size.stretches),
            held_ms: None,
            bytes: None,
            freed: None,
            fives: sets.fives.get(&of).copied(),
            level: 0,
        };
        let of_head = |head: &moon_core::db::backtest_sets::SetHead| {
            let line = bare(Chosen::Set(head.id));
            if head.rule.is_some() {
                return Line {
                    is_rule: true,
                    ..line
                };
            }
            let held = sets.totals.get(&head.id).copied().unwrap_or_default();
            let weight = figures.and_then(|figures| figures.collections.get(&head.id));
            Line {
                from: sets.made.get(&head.id).and_then(|made| made.from),
                coins: Some(held.coins),
                stretches: Some(held.stretches),
                held_ms: Some(held.held_ms),
                bytes: weight.map(|weight| weight.bytes),
                freed: weight.map(|weight| weight.freed),
                ..line
            }
        };
        let all = Line {
            bytes: figures.map(|figures| figures.bytes),
            ..bare(Chosen::All)
        };
        [all, bare(Chosen::Whole)]
            .into_iter()
            .chain(sets.heads.iter().map(of_head))
            .collect()
    }

    /// The lines in the order they stand on screen.
    fn laid_lines(&self, now: &Snapshot, cx: &App) -> Vec<Line> {
        let table = self.ticks[TicksAxis::Backtest].tapes.manage.table.as_ref();
        let (sort, search) = table.map_or((USUAL, String::new()), |table| {
            (table.sort, table.search.read(cx).value().to_string())
        });
        laid(self.set_lines(now), sort, &search)
    }

    /// The box a set is searched in by its name.
    pub(super) fn sets_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search = self.sets_table(window, cx).search.clone();
        div()
            .flex_none()
            .w(design::font_w_px(cx, 130.0))
            .child(covers::covered_input(
                &search,
                MoonInput::new("an-tapes-manage-search")
                    .state(&search)
                    .placeholder(t!("backtest_manage.search").to_string())
                    .cleanable(true)
                    .size(design::INPUT_SIZE),
            ))
            .into_any_element()
    }

    /// The table itself.
    pub(super) fn sets_grid(
        &mut self,
        now: &Snapshot,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let named = self.ticks[TicksAxis::Backtest].tapes.sets.naming.as_ref();
        let named = named.map(Naming::begun);
        let naming = self.naming_input(window, cx);
        let table = self.sets_table(window, cx);
        let (state, scroll, search) = (
            table.state.clone(),
            table.scroll.clone(),
            table.search.clone(),
        );
        let mut lines = self.laid_lines(now, cx);
        if let Some((id, is_new)) = named {
            // The box a name is typed in stands in its row, so the row has to be there to be seen, also
            // when its weight comes in meanwhile and moves it.
            let at = |lines: &[Line]| lines.iter().position(|line| line.of == Chosen::Set(id));
            if is_new && at(&lines).is_none() {
                search.update(cx, |search, cx| search.set_value("", window, cx));
                lines = self.laid_lines(now, cx);
            }
            if let Some(at) = at(&lines) {
                scroll.scroll_to_item(at, ScrollStrategy::Nearest);
            }
        }
        let lines: Rc<Vec<Line>> = Rc::new(lines);
        let chosen = self.ticks[TicksAxis::Backtest].tapes.sets.chosen;
        let is_wide =
            layout::inner_width(self.tuner_host_width, cx) >= design::font_w_px(cx, ALL_FROM_W);
        let cols: Rc<[Col]> = if is_wide {
            Rc::new(Col::ALL)
        } else {
            Rc::new(Col::FEW)
        };
        let counting = !matches!(now.work, Work::None) || now.failed.is_none();
        let tips: Rc<Vec<String>> =
            Rc::new(lines.iter().map(|line| self.set_tip(line.of)).collect());
        let level_w = design::ui_px(cx, LEVEL_W);
        let icon_w = design::font_w_px(cx, 12.0);
        let gap = design::ui_px(cx, 6.0);
        let row_lines = Rc::clone(&lines);
        let row_cols = Rc::clone(&cols);
        let row = move |ix: usize, _: &mut Window, _: &mut App| {
            let Some(line) = row_lines.get(ix) else {
                return MoonDataRow::new(row_cols.iter().map(|_| MoonDataCell::text("")));
            };
            let cells = row_cols.iter().map(|&col| {
                if col != Col::Name {
                    let cell = MoonDataCell::text(cell_text(line, col, counting));
                    return match (col, line.freed) {
                        (Col::Freed, Some(freed)) if freed > 0 => cell,
                        (Col::Bytes, _) => cell,
                        _ => cell.tone(MoonTone::Muted),
                    };
                }
                let named = Chosen::Set(naming.as_ref().map_or(-1, |(id, _)| *id));
                if let Some((id, input)) = naming.as_ref().filter(|_| line.of == named) {
                    return MoonDataCell::element(covers::covered_input(
                        input,
                        MoonInput::new(format!("an-tapes-manage-name-{id}"))
                            .state(input)
                            .size(design::INPUT_SIZE),
                    ));
                }
                let icon = set_icon(line.of, line.is_rule, p);
                let name = h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(gap)
                    .pl(level_w * line.level as f32)
                    .when(line.level > 0, |el| {
                        el.child(div().flex_none().text_color(moon(p.text_muted)).child("└"))
                    })
                    .children(icon.map(|(path, color)| {
                        svg()
                            .path(path)
                            .flex_none()
                            .size(icon_w)
                            .text_color(moon(color))
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(design::ui_font())
                            .child(covers::covered_if(
                                matches!(line.of, Chosen::Set(_)),
                                line.name.clone(),
                            )),
                    );
                let tip = tips.get(ix).cloned().unwrap_or_default();
                MoonDataCell::element(name).tooltip(tip)
            });
            MoonDataRow::new(cells).selected(line.of == chosen)
        };
        let view = cx.entity();
        let (pick, menu, sorted) = (view.clone(), view.clone(), view);
        let (pick_lines, menu_lines) = (Rc::clone(&lines), Rc::clone(&lines));
        let table = MoonDataTable::new(TABLE_ID, lines.len(), row)
            .columns(cols.iter().map(|&col| column(col)))
            .state(&state)
            .track_scroll(&scroll)
            .style(design::table_style(p))
            // The chosen set is the page's own, by its id: a line moves with every sort.
            .controlled_row_selection(true)
            .on_select_row(move |ix, _, app| {
                if let Some(of) = pick_lines.get(ix).map(|line| line.of) {
                    pick.update(app, |this, cx| this.choose_line(of, cx));
                }
            })
            .on_right_click_row(move |ix, window, app| {
                let Some(Chosen::Set(id)) = menu_lines.get(ix).map(|line| line.of) else {
                    return;
                };
                let at = window.mouse_position();
                let items = menu.update(app, |this, cx| this.set_actions(id, cx));
                window.open_fitted_moon_context_menu(
                    app,
                    "an-tapes-set-menu",
                    at,
                    items,
                    150.0,
                    560.0,
                );
            })
            .on_sort(move |key, ascending, _, app| {
                let Some(col) = Col::from_key(key) else {
                    return;
                };
                sorted.update(app, |this, cx| this.sort_sets((col, ascending), cx));
            });
        let shown = lines.len().clamp(ROWS_MIN, ROWS_MAX) as f32;
        let height = design::table_head_h(cx) + design::table_row_h(cx) * shown;
        let searched = lines.is_empty();
        div()
            .id("an-tapes-manage-grid")
            .debug_selector(|| "an-tapes-manage-grid".into())
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.sets_key(ev, window, cx);
            }))
            .flex()
            .flex_col()
            .w_full()
            .flex_none()
            .h(px(height))
            .child(crate::panels::common::data_table_host(
                "an-tapes-manage-host",
                searched,
                t!("backtest_manage.found_none").to_string(),
                p,
                cx,
                table,
            ))
            .into_any_element()
    }

    /// Choose the set of a line, unless it is chosen: the press may be of a double-click.
    fn choose_line(&mut self, of: Chosen, cx: &mut Context<Self>) {
        if self.ticks[TicksAxis::Backtest].tapes.sets.chosen != of {
            self.choose_set(of, cx);
        }
    }

    fn sort_sets(&mut self, sort: (Col, bool), cx: &mut Context<Self>) {
        if let Some(table) = &mut self.manage().table {
            table.sort = sort;
        }
        let preference = TableSortPreference {
            column: sort.0.key().to_string(),
            ascending: sort.1,
        };
        let id = table_persist::ctx_id(TABLE_ID, true);
        table_persist::set_sort(&self.backend.clone(), &id, Some(preference), cx);
        cx.notify();
    }

    /// The keys of the table: up and down walk the sets, F2 names the chosen one, Delete asks about
    /// it.
    fn sets_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let sets = &self.ticks[TicksAxis::Backtest].tapes.sets;
        if sets.naming.is_some() || ev.keystroke.modifiers.modified() {
            return;
        }
        let chosen = sets.chosen;
        match ev.keystroke.key.as_str() {
            key @ ("up" | "down") => {
                let lines = self.laid_lines(&TAPE_WEIGHTS.snapshot(), cx);
                let at = lines.iter().position(|line| line.of == chosen);
                let next = match (at, key) {
                    (None, _) => 0,
                    (Some(at), "up") => at.saturating_sub(1),
                    (Some(at), _) => at + 1,
                };
                if let Some(line) = lines.get(next) {
                    if let Some(table) = &self.manage().table {
                        table.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                    }
                    self.choose_line(line.of, cx);
                }
            }
            "f2" => {
                if let Chosen::Set(id) = chosen {
                    self.rename_set(id, cx);
                }
            }
            "delete" => {
                if let Chosen::Set(id) = chosen {
                    self.ask_delete(id, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// "On the disk 22 GB: sets · your trades · nobody's", with the button that lets the last go.
    pub(super) fn disk_line(
        &self,
        now: &Snapshot,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let row = h_flex()
            .id("an-tapes-manage-disk")
            .debug_selector(|| "an-tapes-manage-disk".into())
            .w_full()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_x(design::ui_px(cx, 10.0))
            .gap_y(design::ui_px(cx, 3.0))
            // As high with the button as without it: the table does not move under the hand.
            .min_h(design::fit_h_px(cx, 34.0, 14.0, 8.0))
            .px(design::ui_px(cx, 12.0))
            .py(design::ui_px(cx, 4.0))
            .font_family(design::ui_font())
            .text_size(design::t_body(cx))
            .text_color(moon(p.text_soft));
        let failed = now.failed.as_ref().map(|error| {
            let error = t!("backtest_manage.failed", error = error).to_string();
            h_flex()
                .min_w_0()
                .items_center()
                .gap(design::ui_px(cx, 6.0))
                .child(covers::covered_whole(
                    div().min_w_0().text_color(moon(p.amber)).child(error),
                ))
                .child(
                    MoonButton::new("an-tapes-manage-again")
                        .variant(MoonButtonVariant::Soft)
                        .mono(false)
                        .label(t!("backtest_manage.again").to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.weigh_sets(cx);
                            cx.notify();
                        }))
                        .render(),
                )
        });
        let muted = |text: String| div().flex_none().text_color(moon(p.text_muted)).child(text);
        let rewriting = is_rewriting().then(|| {
            div()
                .min_w_0()
                .text_color(moon(p.amber))
                .child(t!("backtest_manage.rewriting").to_string())
        });
        let percent = |progress: &TrimProgress| {
            let of = |count: &std::sync::atomic::AtomicU64| count.load(Ordering::Relaxed);
            (of(&progress.done) * 100 / of(&progress.total).max(1)).min(100)
        };
        let work = match &now.work {
            // Whatever is asked of the store waits for that.
            _ if rewriting.is_some() => None,
            Work::Cleaning(progress) => {
                Some(t!("backtest_manage.cleaning", n = percent(progress)).to_string())
            }
            Work::Counting(progress) => {
                Some(t!("backtest_manage.counting", n = percent(progress)).to_string())
            }
            // It is asked for and has not begun.
            Work::None if now.figures.is_none() && now.failed.is_none() => {
                Some(t!("backtest_manage.counting", n = 0).to_string())
            }
            Work::None => None,
        };
        let row = row.children(now.figures.as_deref().map(|figures| {
            let whole = t!("backtest_manage.disk", size = disk(figures));
            let part = |key: &str, bytes: i64| {
                h_flex()
                    .flex_none()
                    .gap(design::ui_px(cx, 4.0))
                    .child(muted(t!(key).to_string()))
                    .child(words::size(bytes))
            };
            let tip = t!("backtest_manage.disk_tip").to_string();
            h_flex()
                .id("an-tapes-manage-parts")
                .flex_wrap()
                .items_center()
                .gap_x(design::ui_px(cx, 10.0))
                .tooltip(crate::panels::common::text_tooltip(tip))
                .child(
                    div()
                        .flex_none()
                        .text_color(moon(p.text))
                        .child(whole.to_string()),
                )
                .child(part("backtest_manage.part.sets", figures.collected))
                .child(part("backtest_manage.part.trades", figures.trades))
                .child(part("backtest_manage.part.nobodys", figures.nobodys))
        }));
        let nobodys = now.figures.as_ref().map_or(0, |figures| figures.nobodys);
        let clean = (nobodys > 0).then(|| {
            let label = t!("backtest_manage.clean", size = words::size(nobodys));
            MoonButton::new("an-tapes-manage-clean")
                .variant(MoonButtonVariant::Soft)
                .mono(false)
                .label(label.to_string())
                .tooltip(match self.awaits_download() {
                    true => t!("backtest_manage.clean_downloading").to_string(),
                    false => t!("backtest_manage.clean_tip").to_string(),
                })
                // While they are counted again, what it says is of before.
                .disabled(
                    self.is_cleaning() || self.awaits_download() || !matches!(now.work, Work::None),
                )
                .on_click(cx.listener(|this, _, window, cx| this.ask_clean(window, cx)))
                .render()
        });
        row.children(clean)
            .children(rewriting)
            .children(work.map(muted))
            .children(failed)
            .into_any_element()
    }
}

fn disk(figures: &Figures) -> String {
    words::size(i64::try_from(figures.file_bytes).unwrap_or(i64::MAX))
}
