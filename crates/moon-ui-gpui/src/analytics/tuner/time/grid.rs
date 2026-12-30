//! Grid of the "By time" mode: THREE field rows, each one a single "from-to".
//!   - "Weekly" (`WorkingWeekTime`): a continuous span over the MINUTE OF THE WEEK, step 1 min,
//!     input/output `day.hh:mm` (day 1..7); e.g. `1.23:44-6.22:22`.
//!   - "Day" (`WorkingTime`, time-of-day mode): window `hh:mm-hh:mm`.
//!   - "In hour" (`WorkingTime`, minute-of-hour mode): window `N-M` (0..59).
//! "Day" and "In hour" are TWO views of the SAME WorkingTime field → their VALUES are
//! mutually exclusive: filling in / auto-suggesting one clears the other.
//! The row CHECKBOXES are independent of that — each only says "consider this field in the
//! sweep". Ticking both WorkingTime rows offers the sweep both formats as competing
//! candidates for the one field, and it keeps whichever earns more; so a full sweep yields
//! at most TWO windows — a week span plus one WorkingTime window.
//!
//! The current value of the strategy fields is simply DISPLAYED as a raw string (parsing
//! is unreliable) — in amber as "in strategy". v1/v2 are fresh input / auto-suggestion; Save writes
//! the non-empty changed fields. The shell (toolbar + suggestion row) is SHARED with the filter.

use crate::problem_report::covers;
use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonCheckbox, MoonInput, MoonInputEvent, MoonInputState, MoonPalette, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::super::AnalyticsView;
use super::super::shared::{TunerKind, glyph_btn};
use super::state::{N_FIELD, fmt_week_ep};
use crate::design;
use crate::design::{moon, moon_alpha};
use moon_core::db::tuner::TimeWindow;

impl AnalyticsView {
    /// Commit a field bound (Blur/Enter): state → WT mutual exclusion → KPIs.
    fn commit_time(
        &mut self,
        vi: usize,
        field: usize,
        is_to: bool,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let slot = &mut self.time_tuner.bounds[vi][field];
        let cur = if is_to { &mut slot.1 } else { &mut slot.0 };
        if *cur == value {
            return;
        }
        *cur = value;
        if vi == 0 {
            self.time_tuner.invalidate_suggest();
        }
        // "Day" and "In hour" are one WorkingTime field: filling one clears the other.
        if field == 1 {
            self.clear_field(vi, 2);
        } else if field == 2 {
            self.clear_field(vi, 1);
        }
        self.rescore_time_draft(cx);
        cx.notify();
    }

    /// Clear both bounds of field `field` in variant `vi` (no recompute — internal helper).
    pub(in crate::analytics::tuner) fn clear_field(&mut self, vi: usize, field: usize) {
        self.time_tuner.bounds[vi][field] = (String::new(), String::new());
        if vi == 0 {
            self.time_tuner.invalidate_suggest();
        }
        self.time_tuner.inputs.remove(&format!("tt{vi}f{field}a"));
        self.time_tuner.inputs.remove(&format!("tt{vi}f{field}b"));
    }

    /// Clear field `field` of variant `vi` (the cell's ✕) + recompute.
    fn time_clear_cell(&mut self, vi: usize, field: usize, cx: &mut Context<Self>) {
        self.clear_field(vi, field);
        self.rescore_time_draft(cx);
        cx.notify();
    }

    /// Copy the WHOLE v2 column → v1 (the ← in the header) — all fields. Mirror of `time_copy_all`.
    fn time_copy_all_back(&mut self, cx: &mut Context<Self>) {
        self.time_tuner.last_pick = None;
        for field in 0..N_FIELD {
            let v = self.time_tuner.bounds[1][field].clone();
            self.set_v1_cell(field, v.0, v.1);
        }
        self.rescore_time_draft(cx);
        cx.notify();
    }

    /// Auto-suggestion into v1 (background): the CHECKED rows only. With both WorkingTime
    /// formats ticked the sweep compares them and answers in the better one; an unchecked
    /// row keeps its value and, for a field nothing may search, pins the sweep to it. Scope
    /// is `tuner_query`. No improvement → the searched rows are cleared.
    pub(in crate::analytics::tuner) fn time_suggest(&mut self, cx: &mut Context<Self>) {
        if self.time_tuner.sugg_busy {
            return;
        }
        let axes = self.time_tuner.axes();
        // Nothing checked: spinning the button to write nothing reads as "found nothing".
        if axes.is_empty() {
            log::info!("analytics: time sweep skipped — no row is checked");
            return;
        }
        self.time_tuner.sugg_seq = self.time_tuner.sugg_seq.wrapping_add(1);
        let req = self.time_tuner.sugg_seq;
        self.time_tuner.sugg_busy = true;
        let q = self.tuner_query();
        let sample_end = q.to;
        let min_n = self.time_tuner.min_trades.trim().parse::<i64>().ok();
        let round = self.time_tuner.round_results;
        let train_frac = self.time_tuner.train_pct as f64 / 100.0;
        self.time_tuner.evaluation = Default::default();
        self.spawn_db(
            true,
            cx,
            move || moon_core::db::tuner::suggest_time_checked(&q, min_n, round, axes, train_frac),
            move |this, sugg, cx| {
                if this.time_tuner.sugg_seq != req {
                    return; // stale auto-suggestion (the strategy/scope changed)
                }
                this.time_tuner.sugg_busy = false;
                match &sugg {
                    Ok(evaluation) => {
                        this.time_tuner.sample_snapshot =
                            super::super::freshness::SampleSnapshot::from_count(
                                evaluation.sample_n,
                                sample_end,
                            );
                        if evaluation.train.is_some() {
                            let s = evaluation.suggestion;
                            // Write ONLY into the FIELDS that were searched. WorkingWeekTime
                            // is its own field: unchecked → untouched, its value pinned the
                            // sweep. WorkingTime is one field behind two rows, so if either
                            // format was searched its answer replaces the pair.
                            if axes.week {
                                // Field 0: the week window as "day.hh:mm".
                                let (w0, w1) = s
                                    .week_span
                                    .map(|(f, t)| (fmt_week_ep(f, false), fmt_week_ep(t, true)))
                                    .unwrap_or_default();
                                this.set_v1_cell(0, w0, w1);
                            }
                            // WorkingTime: the sweep picked the format among the ticked ones,
                            // so its answer names the row — fill it and clear the other view
                            // of the same field. Both unticked → the field is left alone.
                            if axes.day || axes.hour {
                                match s.tod {
                                    Some(window) => {
                                        let (row, other) = match window {
                                            TimeWindow::Day(..) => (1, 2),
                                            TimeWindow::Hour(..) => (2, 1),
                                        };
                                        let (f, t) = window.field_bounds();
                                        this.set_v1_cell(row, f, t);
                                        this.clear_field(0, other);
                                    }
                                    // The sweep owns WorkingTime whenever either format is enabled.
                                    // Clear both views so the saved predicate matches validation.
                                    None => {
                                        this.clear_field(0, 1);
                                        this.clear_field(0, 2);
                                    }
                                }
                            }
                            this.time_tuner.last_pick = Some(this.pick_source_label());
                            this.rescore_time_draft(cx);
                        }
                    }
                    Err(e) => log::warn!("analytics: time auto-suggestion failed — {e}"),
                }
                this.time_tuner.evaluation.apply(sugg);
                cx.notify();
            },
        );
    }

    /// Write `(from, to)` into v1 of field `field` and drop its cached inputs.
    pub(in crate::analytics::tuner) fn set_v1_cell(
        &mut self,
        field: usize,
        from: String,
        to: String,
    ) {
        self.time_tuner.bounds[0][field] = (from, to);
        self.time_tuner.invalidate_suggest();
        self.time_tuner.inputs.remove(&format!("tt0f{field}a"));
        self.time_tuner.inputs.remove(&format!("tt0f{field}b"));
    }

    /// Clear the WHOLE variant column (the ✕ in the header). In v1 — the column the sweep
    /// owns — an unchecked row holds a value the user pinned on purpose, so ✕ leaves it
    /// alone (mirrors the filter tuner's `clear_variant`). v2 is a what-if column nothing
    /// sweeps, so its ✕ clears everything; gating it on a sweep flag would leave rows that
    /// cannot be cleared at all.
    fn time_clear_variant(&mut self, vi: usize, cx: &mut Context<Self>) {
        for field in 0..N_FIELD {
            if vi == 0 && !self.time_tuner.enabled[field] {
                continue;
            }
            self.clear_field(vi, field);
        }
        if vi == 0
            && self.time_tuner.bounds[0]
                .iter()
                .all(|(a, b)| a.is_empty() && b.is_empty())
        {
            self.time_tuner.last_pick = None;
        }
        self.rescore_time_draft(cx);
        cx.notify();
    }

    /// Row checkbox: "consider this field in the sweep" — the filter tuner's rule, and the
    /// three rows are independent. Ticking both WorkingTime formats is meaningful: they
    /// become competing candidates for that one field. No value moves, so the KPIs need no
    /// recompute; only an in-flight sweep, started under the old set, becomes stale.
    fn toggle_time_field(&mut self, field: usize, on: bool, cx: &mut Context<Self>) {
        self.time_tuner.enabled[field] = on;
        self.time_tuner.invalidate_suggest();
        cx.notify();
    }

    /// Copy the WHOLE v1 column → v2 (the → in the header) — all fields.
    fn time_copy_all(&mut self, cx: &mut Context<Self>) {
        for field in 0..N_FIELD {
            self.time_tuner.bounds[1][field] = self.time_tuner.bounds[0][field].clone();
            self.time_tuner.inputs.remove(&format!("tt1f{field}a"));
            self.time_tuner.inputs.remove(&format!("tt1f{field}b"));
        }
        self.rescore_time_draft(cx);
        cx.notify();
    }

    /// `IgnoreTime` switch (YES/NO). A click toggles the manual stage; if we land back on the
    /// current value the stage is dropped (automatic logic). Affects Save, not the KPIs.
    ///
    /// Args:
    ///     cx: GPUI context used to retire a pending Save preview and repaint the switch.
    fn toggle_ignore_time(&mut self, cx: &mut Context<Self>) {
        let cur = self.time_tuner.ignore_cur;
        let next = !self.time_tuner.ignore_effective();
        self.time_tuner.ignore_staged = (next != cur).then_some(next);
        cx.notify();
    }

    /// Ignore-flags row: the `IgnoreTime` switch + the observed GLOBAL `IgnoreFilters`
    /// (with a schedule set, YES → it will be cleared to NO). For the schedule to work,
    /// both must be NO.
    fn time_ignore_row(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        let ig_time = self.time_tuner.ignore_effective();
        let ig_filters = self.time_tuner.ign_filters_cur;
        // Styled like the "By filter" subheadings: table_head background, green = active
        // (ignore=NO), grey = ignored (ignore=YES). Clicking IgnoreTime toggles it.
        let col = |ignored: bool| {
            if ignored {
                moon_alpha(p.text_muted, 0.7)
            } else {
                moon(p.green)
            }
        };
        let mut row = h_flex()
            .w_full()
            .flex_none()
            .px(design::ui_px(cx, 12.0))
            .py(design::ui_px(cx, 3.0))
            .gap(design::ui_px(cx, 10.0))
            .items_center()
            .bg(moon_alpha(p.table_head, 0.6))
            .border_t_1()
            .border_color(moon_alpha(p.border, 0.7))
            // Facet skin: lit like the "By filter" subheadings it is styled after.
            .when(design::is_facet(cx), |el| {
                design::facet_top_rule(
                    el.bg(design::facet_sheen(p, design::FACET_SECTION_SHEEN)),
                    design::facet_ink(p, design::FACET_PANEL_RULE),
                )
            })
            .text_size(design::t_caption(cx))
            .child(div().text_color(moon(p.text_soft)).child("IgnoreTime"))
            .child(
                div()
                    .id("tun-ign-IgnoreTime")
                    .cursor_pointer()
                    .text_color(col(ig_time))
                    .child(if ig_time { "ignore=YES" } else { "ignore=NO" })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_ignore_time(cx))),
            );
        // The global IgnoreFilters gates time as well; shown read-only (with a schedule YES → NO).
        if ig_filters {
            row = row
                .child(div().text_color(moon(p.text_soft)).child("IgnoreFilters"))
                .child(div().text_color(col(true)).child("ignore=YES"));
        }
        row.into_any_element()
    }

    /// One-line caption above the schedule grid: the hour windows below are computed and applied
    /// on the CORE's own clock, which the user decided must never be silently ambiguous — the
    /// hours it shows may not match the clock on the user's screen. Reuses the compact-caption
    /// chrome `time_ignore_row` already established rather than inventing a second one.
    ///
    /// Args:
    ///     p: Active Moon palette used for the caption colour.
    ///     cx: GPUI context used to resolve caption spacing and typography.
    ///
    /// Returns:
    ///     The schedule-grid caption element.
    fn core_clock_note(&self, p: MoonPalette, cx: &Context<Self>) -> AnyElement {
        div()
            .w_full()
            .flex_none()
            .px(design::ui_px(cx, 12.0))
            .py(design::ui_px(cx, 3.0))
            .font_family(design::ui_font())
            .text_size(design::t_caption(cx))
            .text_color(moon(p.text_soft))
            .child(t!("analytics.tuner.time.core_clock_note").to_string())
            .into_any_element()
    }

    /// Field-bound input with a lazy cache (the tuner's `bound_input` pattern).
    fn time_input(
        &mut self,
        vi: usize,
        field: usize,
        is_to: bool,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<MoonInputState> {
        let id = format!("tt{vi}f{field}{}", if is_to { "b" } else { "a" });
        if let Some(state) = self.time_tuner.inputs.get(&id) {
            return state.clone();
        }
        let slot = &self.time_tuner.bounds[vi][field];
        let value = if is_to {
            slot.1.clone()
        } else {
            slot.0.clone()
        };
        let ph = placeholder.to_string();
        let state = cx.new(|cx| {
            MoonInputState::new(window, cx)
                .default_value(value)
                .placeholder(ph)
        });
        cx.subscribe(&state, move |this, state, ev: &MoonInputEvent, cx| {
            if matches!(ev, MoonInputEvent::Blur | MoonInputEvent::PressEnter { .. }) {
                let value = state.read(cx).value().to_string();
                this.commit_time(vi, field, is_to, value, cx);
            }
        })
        .detach();
        self.time_tuner.inputs.insert(id, state.clone());
        state
    }

    /// Keep the shared run/result rows above the internally scrolling schedule and sliders.
    pub(in crate::analytics::tuner) fn time_grid(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let header = self.shell_toolbar(
            TunerKind::Time,
            t!("analytics.tuner.fields_title").to_string(),
            cx,
        );
        let cfg_row = self.shell_config_row(TunerKind::Time, p, window, cx);
        let ignore_row = self.time_ignore_row(p, cx);
        let clock_note = self.core_clock_note(p, cx);

        let layout = super::super::bounds::GridLayout::new(
            super::super::layout::side_width(self.tuner_host_width, cx),
            true,
            cx,
        );
        let mut grid = v_flex().w_full();
        for variants in layout.sections() {
            grid = grid.child(self.time_table(layout, &variants, p, window, cx));
        }
        // Three heatmap sliders under the rows (Weekly / Day / In hour).
        let sliders = self.time_sliders(p, cx);
        let validation = match self.time_tuner.evaluation.view(|_| false) {
            Ok(result) => super::validation::summary(
                Some(result),
                self.time_tuner.sample_snapshot.materially_changed(
                    self.time_tuner.stats.data().map(|s| s.as_ref()),
                    self.tuner_query().to,
                ),
                p,
                cx,
            ),
            Err(crate::load_state::Note::Loading) => None,
            Err(note) => Some(crate::analytics::note_el(
                "an-time-fit-note",
                note,
                8.0,
                p,
                cx,
            )),
        };

        let fixed = v_flex()
            .w_full()
            .child(header)
            .child(cfg_row)
            .children(validation)
            .child(ignore_row)
            .child(clock_note)
            .into_any_element();
        super::super::layout::parameters(
            fixed,
            v_flex()
                .w_full()
                .child(grid)
                .child(sliders)
                .into_any_element(),
            p,
            window,
            cx,
        )
    }

    /// Paint one complete variant section; the narrow form keeps both variants reachable.
    fn time_table(
        &mut self,
        layout: super::super::bounds::GridLayout,
        variants: &[usize],
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use super::super::bounds::{VariantHead, header};
        let check = div()
            .flex_none()
            .child(
                MoonCheckbox::new("tt-en-all")
                    .checked(self.time_tuner.enabled.iter().all(|&e| e))
                    .size(design::CONTROL_TIER)
                    .on_change({
                        let view = cx.entity();
                        move |on: &bool, _, app| {
                            let on = *on;
                            view.update(app, |this, cx| {
                                this.time_tuner.enabled = [on; N_FIELD];
                                this.time_tuner.invalidate_suggest();
                                cx.notify();
                            });
                        }
                    }),
            )
            .into_any_element();
        let name = layout
            .name_cell()
            .truncate()
            .child(t!("analytics.tuner.field").to_string())
            .into_any_element();
        let heads = variants
            .iter()
            .map(|&vi| VariantHead {
                index: vi,
                copy: glyph_btn(
                    if vi == 0 { "tt-cp-col" } else { "tt-cpb-col" },
                    if vi == 0 { "→" } else { "←" },
                    t!(if vi == 0 {
                        "analytics.time.tip_to_v2"
                    } else {
                        "analytics.time.tip_to_v1"
                    })
                    .to_string(),
                    p.amber,
                    p,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if vi == 0 {
                        this.time_copy_all(cx);
                    } else {
                        this.time_copy_all_back(cx);
                    }
                }))
                .into_any_element(),
                clear: glyph_btn(
                    format!("tt-clr-col-{vi}"),
                    "✕",
                    t!("analytics.time.tip_clear_all").to_string(),
                    p.orange,
                    p,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.time_clear_variant(vi, cx)))
                .into_any_element(),
            })
            .collect();
        let head = header(
            layout,
            format!("time-grid-head-{}", variants[0]),
            check,
            name,
            heads,
            p,
            cx,
        );
        let mut table = v_flex()
            .id(("time-grid-section", variants[0]))
            .w_full()
            .flex_none()
            .child(head);
        for field in 0..N_FIELD {
            table = table.child(self.time_row(field, layout, variants, p, window, cx));
        }
        table.into_any_element()
    }

    /// A single field row (0 Weekly · 1 Day · 2 In hour). Placeholder depends on the field.
    fn time_row(
        &mut self,
        field: usize,
        layout: super::super::bounds::GridLayout,
        variants: &[usize],
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (label_key, ph, cur_idx) = match field {
            0 => ("analytics.time.field_week", "d.hh:mm", 0usize),
            1 => ("analytics.time.field_day", "hh:mm", 1usize),
            _ => ("analytics.time.field_hour", "0..59", 1usize),
        };
        // `current_if_single` centralizes the rule: the "in strategy" value is the anchor's, so
        // show it only for a lone selection; several selected → None → "varies" (each differs).
        let cur = self.current_if_single(self.time_tuner.current_raw[cur_idx].trim().to_string());
        let current_tip = match cur.as_deref() {
            Some(value) if !value.is_empty() => value.to_string(),
            Some(_) => "—".to_string(),
            None => t!("analytics.time.cur_varies").to_string(),
        };
        // Dim whichever of the Day/Hour pair is unused (they are one WorkingTime field).
        let dim = matches!(
            (field, self.time_tuner.active_wt(0)),
            (1, Some(2)) | (2, Some(1))
        );

        let enabled = self.time_tuner.enabled[field];
        // The checkbox lives OUTSIDE the dimmable content: a row is dimmed when the other
        // half of the WorkingTime pair holds the value, but its box still governs whether
        // that format is swept — so it must stay fully legible and clickable.
        let tip = t!("analytics.time.tip_pick").to_string();
        let check = div()
            .id(SharedString::from(format!("tt-en-w-{field}")))
            .flex_none()
            .tooltip(crate::panels::common::text_tooltip(tip))
            .child(
                MoonCheckbox::new(SharedString::from(format!("tt-en-{field}")))
                    .checked(enabled)
                    .size(design::CONTROL_TIER)
                    .on_change({
                        let view = cx.entity();
                        move |ch: &bool, _w, app| {
                            let on = *ch;
                            view.update(app, |this, cx| this.toggle_time_field(field, on, cx));
                        }
                    }),
            );
        let mut row = h_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            // Must match the header gap, or the columns drift apart.
            .gap(design::ui_px(cx, super::super::bounds::GAP))
            .opacity(if dim { 0.45 } else { 1.0 })
            .child(
                // Field name column — wide enough for the full "WorkingWeekTime" on one line;
                // truncates as a safety net.
                layout
                    .name_cell()
                    .id(SharedString::from(format!("tt-name-{field}")))
                    .tooltip(crate::panels::common::text_tooltip(format!(
                        "{}: {}",
                        t!(label_key),
                        current_tip
                    )))
                    .truncate()
                    .font_family(design::mono())
                    .text_color(moon(p.text))
                    .child(t!(label_key).to_string()),
            )
            // "in strategy" — the field's raw current value (in amber); on multi-select — "varies".
            .when(!layout.compact, |el| {
                el.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(design::t_body(cx))
                        .text_color(moon(match &cur {
                            Some(c) if !c.is_empty() => p.amber,
                            _ => p.text_muted,
                        }))
                        .child(match cur {
                            Some(c) if !c.is_empty() => covers::covered_whole(c),
                            Some(_) => "—".into_any_element(),
                            None => t!("analytics.time.cur_varies")
                                .to_string()
                                .into_any_element(),
                        }),
                )
            });
        for &vi in variants {
            for is_to in [false, true] {
                // Spacer under the header's copy arrow (it sits between "from" and "to"), so the
                // row columns stay aligned with the header.
                if is_to {
                    row = row.child(div().w(design::ui_px(cx, 12.0)).flex_none());
                }
                let input = self.time_input(vi, field, is_to, ph, window, cx);
                // A filled field gets an accent border to stand out from an empty one (which shows
                // only the placeholder). Empty → transparent border (no layout shift).
                let filled = {
                    let slot = &self.time_tuner.bounds[vi][field];
                    let v = if is_to { &slot.1 } else { &slot.0 };
                    !v.trim().is_empty()
                };
                row = row.child(
                    div()
                        .w(design::font_w_px(cx, layout.input))
                        .flex_none()
                        .rounded(design::ui_px(cx, 4.0))
                        .border_1()
                        .border_color(if filled {
                            moon(p.accent)
                        } else {
                            moon_alpha(p.border, 0.0)
                        })
                        .child(covers::covered_input(
                            &input,
                            MoonInput::new(SharedString::from(format!(
                                "tt-in-{vi}-{field}-{is_to}"
                            )))
                            .state(&input)
                            .size(design::INPUT_SIZE),
                        )),
                );
            }
            row = row.child(
                glyph_btn(
                    SharedString::from(format!("tt-clr-{vi}-{field}")),
                    "✕",
                    t!("analytics.time.tip_clear").to_string(),
                    p.orange,
                    p,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.time_clear_cell(vi, field, cx))),
            );
        }
        // Outer shell carries the row chrome; the checkbox sits before the dimmable content.
        layout
            .row(cx)
            .py(design::ui_px(cx, 3.0))
            .items_center()
            .gap(design::ui_px(cx, super::super::bounds::GAP))
            .border_t_1()
            .border_color(moon_alpha(p.border, 0.5))
            .child(check)
            .child(row)
            .into_any_element()
    }
}
