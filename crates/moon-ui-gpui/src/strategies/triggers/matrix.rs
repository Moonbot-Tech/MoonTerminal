//! «Key × core» matrix: who uses every key number on every core in scope, the free numbers per
//! core with "consecutive needed", and the key popup of any cell.
//!
//! Wide, it is one table — keys down, cores across. When the cores do not fit the right side, it
//! lays the same rows out core by core, one block under another, rather than scrolling sideways.
//!
//! Everything here builds elements from a [`PaneModel`]; per repaint only the visible cells read
//! their key's users from the map.

use std::collections::HashMap;
use std::rc::Rc;

use crate::problem_report::covers::{self, Alias, covered_name};
use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::feed::TriggerCoins;
use moon_core::feed::trigger_keys::{CoreKeys, KEY_MAX, KEY_MIN, KeyUse, SetVia};
use moon_core::session::CoreId;
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonDataCell, MoonDataRow, MoonDataTable, MoonDataTableColumn,
    MoonDataTableState, MoonNotification, MoonPalette, MoonSize, MoonStepper, MoonWindowExt as _,
    h_flex, v_flex,
};
use rust_i18n::t;

use super::chips::{ChipRole, role_color};
use super::scheme::lane_color;
use super::{PaneModel, ScopedCore};
use crate::design;
use crate::design::{moon, moon_alpha};
use crate::strategies::StrategiesView;

/// Width of the key column, in design units.
const KEY_COL_W: f32 = 52.0;
/// Width a core column needs to show its badges: four of them (a setter, a start, a blacklist
/// and a clear) is the most one key carries on a core in practice.
const CORE_COL_MIN: f32 = 104.0;
/// Width a core column takes: compact, so a key reads across the cores in one glance.
const CORE_COL_W: f32 = 128.0;

/// A role's letter badge in a cell, and the tooltip that spells it out.
fn badge(role: ChipRole) -> (&'static str, &'static str) {
    match role {
        ChipRole::Set(SetVia::Signal) => ("K", "strat.trig_badge_k"),
        ChipRole::Set(SetVia::Buy) => ("KB", "strat.trig_badge_kb"),
        ChipRole::Set(SetVia::Profit) => ("KP", "strat.trig_badge_kp"),
        ChipRole::Set(SetVia::Loss) => ("KL", "strat.trig_badge_kl"),
        ChipRole::Start => ("W", "strat.trig_badge_w"),
        ChipRole::Block { sell: false } => ("B", "strat.trig_badge_b"),
        ChipRole::Block { sell: true } => ("S", "strat.trig_badge_s"),
        ChipRole::Clear => ("C", "strat.trig_badge_c"),
    }
}

/// A badge's fill and text. The fill is the role's colour from the tree chips and the key popup
/// rows ([`role_color`]), so one role reads the same everywhere in the window; the two blacklist
/// kinds share red and differ by their letter.
fn badge_colors(role: ChipRole, p: &MoonPalette) -> (u32, u32) {
    let fill = role_color(role, p);
    let ink = match role {
        ChipRole::Block { .. } => p.text,
        _ => p.on_accent,
    };
    (fill, ink)
}

/// The roles a key carries on one core, each with how many strategies and whether all of them
/// are quiet (off or never running).
fn cell_roles(map: &CoreKeys, u: &KeyUse) -> Vec<(ChipRole, usize, bool)> {
    fn push<'a>(
        out: &mut Vec<(ChipRole, usize, bool)>,
        map: &CoreKeys,
        role: ChipRole,
        ids: impl Iterator<Item = &'a u64>,
    ) {
        let mut count = 0;
        let mut all_quiet = true;
        for id in ids {
            count += 1;
            all_quiet = all_quiet && map.strategies.get(id).is_none_or(|s| !s.runs());
        }
        if count != 0 {
            out.push((role, count, all_quiet));
        }
    }
    let mut out = Vec::new();
    for via in [SetVia::Signal, SetVia::Buy, SetVia::Profit, SetVia::Loss] {
        push(
            &mut out,
            map,
            ChipRole::Set(via),
            u.setters
                .iter()
                .filter(|(_, v)| *v == via)
                .map(|(id, _)| id),
        );
    }
    push(
        &mut out,
        map,
        ChipRole::Start,
        u.starters.iter().map(|(id, _)| id),
    );
    push(
        &mut out,
        map,
        ChipRole::Block { sell: false },
        u.blockers.iter().filter(|b| !b.2).map(|b| &b.0),
    );
    push(
        &mut out,
        map,
        ChipRole::Block { sell: true },
        u.blockers.iter().filter(|b| b.2).map(|b| &b.0),
    );
    push(
        &mut out,
        map,
        ChipRole::Clear,
        u.clearers.iter().chain(u.wipers.iter()),
    );
    out
}

impl StrategiesView {
    /// The matrix for `model`, added to `pane` under the top the two views share; `window` caps
    /// the height of the key popups of the narrow, core-by-core form.
    pub(super) fn matrix_pane(
        &mut self,
        pane: Stateful<Div>,
        model: &Rc<PaneModel>,
        names: &HashMap<CoreId, String>,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = MoonPalette::active(cx);
        let name = |core: CoreId| {
            names
                .get(&core)
                .cloned()
                .unwrap_or_else(|| core.to_string())
        };
        if model.cores.is_empty() {
            let text = match model.narrowed {
                true => t!("strat.trig_empty_selection"),
                false => t!("strat.trig_empty"),
            };
            return pane
                .child(
                    div()
                        .p(design::ui_px(cx, 16.0))
                        .text_color(moon(p.text_muted))
                        .child(text.to_string()),
                )
                .into_any_element();
        }
        let free = self.free_strip(model, &name, cx);
        if model.keys.is_empty() {
            return pane
                .child(
                    div()
                        .id("strat-trig-free-only")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(free),
                )
                .child(
                    div()
                        .p(design::ui_px(cx, 16.0))
                        .text_color(moon(p.text_muted))
                        .child(t!("strat.trig_no_keys_in_selection").to_string()),
                )
                .into_any_element();
        }
        let legend = div()
            .px(design::ui_px(cx, 12.0))
            .py(design::ui_px(cx, 4.0))
            .text_size(design::t_caption(cx))
            .text_color(moon(p.text_muted))
            .child(t!("strat.trig_legend").to_string());
        let needed = KEY_COL_W + model.cores.len() as f32 * CORE_COL_MIN + 24.0;
        let body = match width >= needed {
            true => self.matrix_table(model, &name, cx),
            false => self.matrix_blocks(model, &name, window, cx),
        };
        pane.child(matrix_sections(free, legend, body))
            .into_any_element()
    }

    /// The totals over the scope as tiles: cores, keys in use, strategies with triggers, how many
    /// of them are on, remarks.
    pub(super) fn stat_tiles(model: &PaneModel, compact: bool, cx: &App) -> AnyElement {
        let p = MoonPalette::active(cx);
        let tile = |n: usize, label: &str, warn: bool| {
            v_flex()
                .when(compact, |tile| tile.flex_1().min_w_0())
                .when(!compact, |tile| {
                    tile.flex_none().min_w(design::ui_px(cx, 112.0))
                })
                .px(design::ui_px(cx, if compact { 4.0 } else { 12.0 }))
                .py(design::ui_px(cx, if compact { 2.0 } else { 6.0 }))
                .rounded(design::ui_px(cx, 4.0))
                .border_1()
                .border_color(moon(p.border))
                .bg(moon(p.surface))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(design::mono())
                        .text_size(design::t_title(cx))
                        .text_color(moon(if warn { p.amber } else { p.accent }))
                        .child(n.to_string()),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("trig-stat-{label}")))
                        .min_w_0()
                        .truncate()
                        .when(compact, |cell| {
                            cell.tooltip(crate::panels::common::text_tooltip(format!(
                                "{label} · {n}"
                            )))
                        })
                        .text_size(design::t_caption(cx))
                        .text_color(moon(p.text_soft))
                        .child(label.to_string()),
                )
        };
        h_flex()
            .flex_none()
            .when(!compact, |row| row.flex_wrap())
            .gap(design::ui_px(cx, if compact { 4.0 } else { 10.0 }))
            .px(design::ui_px(cx, 12.0))
            .pb(design::ui_px(cx, 10.0))
            .child(tile(model.cores.len(), &t!("strat.trig_tile_cores"), false))
            .child(tile(model.keys.len(), &t!("strat.trig_tile_keys"), false))
            .child(tile(
                model.strategies,
                &t!("strat.trig_tile_strategies"),
                false,
            ))
            .child(tile(model.on, &t!("strat.trig_tile_on"), false))
            .child(tile(
                model.issues,
                &t!("strat.trig_tile_issues"),
                model.issues > 0,
            ))
            .into_any_element()
    }

    /// Free numbers per core as runs; runs at least "consecutive needed" long stand out, and a
    /// click copies their first numbers. The ✕ at the right edge of a core's row clears every key
    /// number on that core: which of them are lit is not on the wire.
    fn free_strip(
        &self,
        model: &PaneModel,
        name: &dyn Fn(CoreId) -> String,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = MoonPalette::active(cx);
        let need = self.triggers.need;
        let view = cx.entity();
        let reset_view = view.clone();
        let head = h_flex()
            .flex_wrap()
            .items_center()
            .gap(design::ui_px(cx, 8.0))
            .child(
                div()
                    .text_color(moon(p.text))
                    .child(t!("strat.trig_free_title").to_string()),
            )
            .child(
                div()
                    .text_color(moon(p.text_soft))
                    .child(t!("strat.trig_free_need").to_string()),
            )
            .child(
                MoonStepper::new("strat-trig-need")
                    .value(f32::from(need))
                    .range(1.0, f32::from(KEY_MAX))
                    .step(1.0)
                    .precision(0)
                    .on_change(move |v, _window, app| {
                        let v = v.round().clamp(1.0, f32::from(KEY_MAX)) as u16;
                        view.update(app, |this, cx| {
                            if this.triggers.need != v {
                                this.triggers.need = v;
                                cx.notify();
                            }
                        });
                    })
                    .render(),
            );
        let hint = div()
            .w_full()
            .text_color(moon(p.text_muted))
            .child(t!("strat.trig_free_hint", n = need).to_string());
        let mut strip = v_flex()
            .flex_none()
            .gap(design::ui_px(cx, 6.0))
            .px(design::ui_px(cx, 12.0))
            .pb(design::ui_px(cx, 10.0))
            .border_b_1()
            .border_color(moon(p.border))
            .child(head)
            .child(hint);
        for (lane, ((core, map, _), runs)) in model.cores.iter().zip(&model.free_runs).enumerate() {
            let core = *core;
            strip = strip.child(
                h_flex()
                    .items_start()
                    .gap(design::ui_px(cx, 8.0))
                    .child(
                        h_flex()
                            .flex_none()
                            .w(design::ui_px(cx, 110.0))
                            .gap(design::ui_px(cx, 6.0))
                            .items_center()
                            .font_family(design::mono())
                            .child(
                                div()
                                    .flex_none()
                                    .w(design::ui_px(cx, 3.0))
                                    .h(design::ui_px(cx, 12.0))
                                    .bg(moon(lane_color(lane, &p))),
                            )
                            .child(covered_name(
                                Alias::Core(core),
                                div().truncate().text_color(moon(p.text)).child(name(core)),
                            ))
                            .child(
                                div()
                                    .text_color(moon(p.text_muted))
                                    .child(map.free.len().to_string()),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .flex_wrap()
                            .gap(design::ui_px(cx, 4.0))
                            .children(
                                runs.iter()
                                    .map(|(a, b)| free_run(core, *a, *b, need, p, cx)),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .child(reset_button(&reset_view, core, name(core))),
                    ),
            );
        }
        strip.into_any_element()
    }

    /// What one cell draws: a letter badge per role the key carries on the core — the strategy
    /// count in its tooltip, faded when every strategy in the role is off or idle — or, for a key
    /// the core does not use, an empty cell tinted when most cores in scope use it.
    fn cell_body(&self, core: CoreId, map: &CoreKeys, key: u16, gap: bool, cx: &App) -> AnyElement {
        let p = MoonPalette::active(cx);
        let id = SharedString::from(format!("trig-cell-{core}-{key}"));
        let Some(u) = map.keys.get(&key) else {
            // A free cell has no content to size it, and the popup wraps it as it is: without its
            // own size it would be zero by zero, neither visible nor clickable.
            return div()
                .id(id)
                .w(design::ui_px(cx, CORE_COL_MIN - 16.0))
                .h(design::ui_px(cx, 18.0))
                .rounded(design::ui_px(cx, 2.0))
                .cursor_pointer()
                .when(gap, |c| {
                    c.bg(moon_alpha(p.amber, 0.2))
                        .tooltip(crate::panels::common::text_tooltip(
                            t!("strat.trig_gap_tip").to_string(),
                        ))
                })
                .into_any_element();
        };
        let bad = map.issues_of_key(key).next().is_some();
        h_flex()
            .id(id)
            .size_full()
            .items_center()
            .gap(design::ui_px(cx, 3.0))
            .px(design::ui_px(cx, 3.0))
            .rounded(design::ui_px(cx, 2.0))
            .cursor_pointer()
            .when(bad, |c| c.border_1().border_color(moon(p.amber)))
            .children(
                cell_roles(map, u)
                    .into_iter()
                    .enumerate()
                    .map(|(i, (role, n, quiet))| {
                        let (letter, tip) = badge(role);
                        let (fill, ink) = badge_colors(role, &p);
                        div()
                            .id(SharedString::from(format!("trig-cell-{core}-{key}-{i}")))
                            .flex_none()
                            .min_w(design::ui_px(cx, 16.0))
                            .px(design::ui_px(cx, 3.0))
                            .rounded(design::ui_px(cx, 2.0))
                            .bg(moon(fill))
                            .text_color(moon(ink))
                            .font_family(design::mono())
                            .text_size(design::t_caption(cx))
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex()
                            .justify_center()
                            .when(quiet, |b| b.opacity(0.35))
                            .child(letter)
                            .tooltip(crate::panels::common::text_tooltip(
                                t!(tip, n = n).to_string(),
                            ))
                    }),
            )
            .into_any_element()
    }

    /// A cell wrapped in its popup; `window` caps the popup's height.
    #[allow(clippy::too_many_arguments)] // A cell is a core, a key, its map and its gap mark.
    fn cell(
        &self,
        view: &Entity<Self>,
        core: CoreId,
        core_name: &str,
        map: &CoreKeys,
        key: u16,
        gap: bool,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        self.key_popup(
            view,
            core,
            core_name,
            key,
            None,
            self.cell_body(core, map, key, gap, cx),
            window,
            cx,
        )
        .into_any_element()
    }

    /// Keys down, cores across.
    fn matrix_table(
        &mut self,
        model: &Rc<PaneModel>,
        name: &dyn Fn(CoreId) -> String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = MoonPalette::active(cx);
        let state = self
            .triggers
            .table
            .get_or_insert_with(|| cx.new(|_| MoonDataTableState::new()))
            .clone();
        let mut columns = vec![
            MoonDataTableColumn::new("key", t!("strat.trig_col_key").to_string(), KEY_COL_W)
                .fixed_left()
                .no_grow()
                .center(),
        ];
        columns.extend(model.cores.iter().map(|(core, _, _)| {
            MoonDataTableColumn::new(
                SharedString::from(format!("core-{core}")),
                // Table headers take strings only. Keep the fixed column and omit its private title.
                if covers::active() {
                    format!("#{core}")
                } else {
                    name(*core)
                },
                CORE_COL_W,
            )
            .min_width(CORE_COL_MIN)
            // A core column keeps its own width: stretched to fill the pane, three cores land a
            // screen apart and the row stops reading as one key across cores.
            .no_grow()
        }));
        // Rows are built by the table for the rows it shows, reading the view from the app the
        // way a cell's popup needs it.
        let view = cx.entity();
        let names: Rc<Vec<String>> = Rc::new(model.cores.iter().map(|c| name(c.0)).collect());
        let model = model.clone();
        let count = model.keys.len();
        let table = MoonDataTable::new("strat-trig-matrix", count, move |ix, window, app| {
            let Some(key) = model.keys.get(ix).copied() else {
                return MoonDataRow::new(Vec::<MoonDataCell>::new());
            };
            let this = view.read(app);
            let mut cells = vec![MoonDataCell::text(key.to_string())];
            let gap = model.is_gap(key);
            for ((core, map, narrow), core_name) in model.cores.iter().zip(names.iter()) {
                let included = narrow.as_ref().is_none_or(|n| n.keys.contains(&key));
                cells.push(match included {
                    true => MoonDataCell::element(this.cell(
                        &view,
                        *core,
                        core_name,
                        map,
                        key,
                        gap && !map.keys.contains_key(&key),
                        window,
                        app,
                    )),
                    false => MoonDataCell::text(""),
                });
            }
            MoonDataRow::new(cells)
        })
        .columns(columns)
        .state(&state)
        .style(design::table_style(p));
        div().flex_1().min_h_0().child(table).into_any_element()
    }

    /// The same rows, core by core, for a right side too narrow for every core column.
    fn matrix_blocks(
        &self,
        model: &PaneModel,
        name: &dyn Fn(CoreId) -> String,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = MoonPalette::active(cx);
        let view = cx.entity();
        let mut list = v_flex()
            .id("strat-trig-blocks")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(design::ui_px(cx, 12.0))
            .py(design::ui_px(cx, 8.0))
            .gap(design::ui_px(cx, 12.0));
        for scoped in &model.cores {
            let (core, map, narrow): &ScopedCore = scoped;
            let core_name = name(*core);
            let mut block = v_flex().flex_none().gap(design::ui_px(cx, 2.0)).child(
                div()
                    .pb(design::ui_px(cx, 2.0))
                    .border_b_1()
                    .border_color(moon(p.border))
                    .font_family(design::mono())
                    .text_color(moon(p.blue))
                    .child(covered_name(Alias::Core(*core), core_name.clone())),
            );
            // The same rows as the table's column for this core: free keys included, so a key can
            // be armed here on a core that does not use it yet.
            for key in model
                .keys
                .iter()
                .filter(|k| narrow.as_ref().is_none_or(|n| n.keys.contains(*k)))
            {
                let gap = !map.keys.contains_key(key) && model.is_gap(*key);
                block = block.child(
                    h_flex()
                        .gap(design::ui_px(cx, 8.0))
                        .items_center()
                        .child(
                            div()
                                .flex_none()
                                .w(design::ui_px(cx, KEY_COL_W - 16.0))
                                .font_family(design::mono())
                                .text_color(moon(p.text))
                                .child(key.to_string()),
                        )
                        .child(div().flex_1().min_w_0().child(
                            self.cell(&view, *core, &core_name, map, *key, gap, window, cx),
                        )),
                );
            }
            list = list.child(block);
        }
        list.into_any_element()
    }
}

/// A long list of free keys gets its own scroll area. Its limit is relative
/// to the height left after the view switch and totals, even at high zoom.
pub(super) fn matrix_sections(free: AnyElement, legend: Div, body: AnyElement) -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .child(
            div()
                .id("strat-trig-free")
                .max_h(relative(0.4))
                .flex_none()
                .overflow_y_scroll()
                .child(legend)
                .child(free),
        )
        .child(body)
}

/// The ✕ that clears every key of one core on every coin, once the dialog it opens is confirmed.
fn reset_button(view: &Entity<StrategiesView>, core: CoreId, core_name: String) -> AnyElement {
    let view = view.clone();
    MoonButton::new(SharedString::from(format!("trig-reset-{core}")))
        .label(design::GLYPH_CLOSE)
        .size(MoonSize::Xs)
        .variant(MoonButtonVariant::Ghost)
        .tooltip(t!("strat.trig_reset_tip", core = core_name).to_string())
        .on_click(move |_, window, app| {
            confirm_reset(view.clone(), core, core_name.clone(), window, app)
        })
        .render()
        .into_any_element()
}

/// Ask before clearing every key of `core`, the news keys included, on every coin it trades.
/// Only Yes sends.
fn confirm_reset(
    view: Entity<StrategiesView>,
    core: CoreId,
    core_name: String,
    window: &mut Window,
    app: &mut App,
) {
    window.open_unique_moon_dialog("strat-trig-reset", app, move |dialog, _window, cx| {
        let view = view.clone();
        let core_name = core_name.clone();
        crate::panels::problem_confirm_dialog(
            dialog,
            t!("strat.trig_reset_title").to_string(),
            t!(
                "strat.trig_reset_confirm",
                core = core_name.as_str(),
                first = KEY_MIN,
                last = KEY_MAX
            )
            .to_string(),
            Rc::from([]),
            "strat-trig-reset",
            MoonButtonVariant::Danger,
            cx,
            move |window, app| {
                let keys: Vec<u16> = (KEY_MIN..=KEY_MAX).collect();
                let sent = view
                    .read(app)
                    .send_triggers(core, false, &keys, TriggerCoins::All, app);
                let note = match sent {
                    Ok(()) => MoonNotification::info(
                        t!("strat.trig_reset_sent", core = core_name.as_str()).to_string(),
                    ),
                    Err(error) => MoonNotification::warning(format!("{core_name}: {error}")),
                };
                window.push_notification(note, app);
            },
        )
    });
}

/// One free run as a chip: «a–b (len)», standing out when it is at least `need` long; a click
/// copies its first `need` numbers.
fn free_run(core: CoreId, a: u16, b: u16, need: u16, p: MoonPalette, cx: &App) -> Stateful<Div> {
    let len = usize::from(b - a) + 1;
    let fits = len >= usize::from(need);
    let copy = (a..=b)
        .take(usize::from(need).min(len))
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let label = match a == b {
        true => a.to_string(),
        false => format!("{a}–{b}"),
    };
    let tip = t!("strat.trig_free_run_tip", n = len, copy = copy.clone()).to_string();
    div()
        .id(SharedString::from(format!("trig-free-{core}-{a}")))
        .flex_none()
        .px(design::ui_px(cx, 6.0))
        .rounded(design::ui_px(cx, 3.0))
        .border_1()
        .border_color(match fits {
            true => moon_alpha(p.green, 0.55),
            false => moon(p.border),
        })
        .bg(moon(p.surface))
        .font_family(design::mono())
        .text_color(moon(if fits { p.text } else { p.text_soft }))
        .cursor_pointer()
        .hover(move |s| s.border_color(moon(p.accent)))
        .flex()
        .gap(design::ui_px(cx, 4.0))
        .child(label)
        .child(div().text_color(moon(p.text_muted)).child(len.to_string()))
        .tooltip(crate::panels::common::text_tooltip(tip))
        .on_click(move |_, window, app| {
            app.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
            window.push_notification(
                MoonNotification::info(t!("strat.trig_copied", what = copy.clone()).to_string()),
                app,
            );
        })
}
