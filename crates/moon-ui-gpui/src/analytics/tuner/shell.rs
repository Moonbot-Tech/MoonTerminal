//! Shared Parameters write header and per-axis settings, run and result bands.
//!
//! Each axis keeps its own search operations and settings; only their presentation is aligned.
//! Rounding belongs beside the fitting budget. Copy and Save retain their original guarded
//! callbacks in the common header, while status and validation sit below the run controls.

use crate::problem_report::covers;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::db::ReadFail;
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonCheckbox, MoonDropdown, MoonInput,
    MoonInputEvent, MoonInputState, MoonPalette, MoonPopover, MoonPopoverPlacement, MoonTag,
    h_flex, v_flex,
};
use rust_i18n::t;

use super::super::AnalyticsView;
use super::filter::state::{
    SuggestJob, SuggestState, SuggestWork, canonical_iters, edge_options, iters_of, persist_seed,
};
use super::shared::TunerKind;
use crate::design;
use crate::design::{moon, moon_alpha};

/// Content width of the suggestion settings popover, before the font scale and the component's
/// own padding, which [`MoonPopover::content_width_font`] adds.
const SETTINGS_POPUP_W: f32 = 250.0;

/// Which settings box of a suggestion row is being built.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum CfgInput {
    /// Restart count of the joint search ("By filter" only).
    Restarts,
    /// Minimum trades a suggestion must retain.
    MinTrades,
    /// Base seed of the random restarts ("By filter" only).
    Seed,
}

/// Cache key of one settings box, as one `&'static str` per axis-and-box pair.
///
/// Spelled out rather than composed with `format!` for two reasons: the ids are read on every
/// frame, so building them would allocate per box per frame; and the one place that used to
/// hand-write a composed id — the seed box, evicted by name when a seed is pinned — could drift
/// from the builder with no compiler help, turning that button into a silent no-op.
fn cfg_input_id(kind: TunerKind, which: CfgInput) -> &'static str {
    match (kind, which) {
        (TunerKind::Filter, CfgInput::Restarts) => "f-cfg-it",
        (TunerKind::Filter, CfgInput::MinTrades) => "f-cfg-mn",
        (TunerKind::Filter, CfgInput::Seed) => "f-cfg-seed",
        (TunerKind::Time, CfgInput::Restarts) => "t-cfg-it",
        (TunerKind::Time, CfgInput::MinTrades) => "t-cfg-mn",
        (TunerKind::Time, CfgInput::Seed) => "t-cfg-seed",
        (TunerKind::Coins, CfgInput::Restarts) => "c-cfg-it",
        (TunerKind::Coins, CfgInput::MinTrades) => "c-cfg-mn",
        (TunerKind::Coins, CfgInput::Seed) => "c-cfg-seed",
        (TunerKind::Ticks(_), CfgInput::Restarts) => "x-cfg-it",
        (TunerKind::Ticks(_), CfgInput::MinTrades) => "x-cfg-mn",
        (TunerKind::Ticks(_), CfgInput::Seed) => "x-cfg-seed",
    }
}

/// A muted caption standing next to a settings control.
fn cfg_label(text: String, p: MoonPalette) -> Div {
    div().flex_none().text_color(moon(p.text_muted)).child(text)
}

/// A seed shortened to what the settings row can hold, keeping both ends.
///
/// A drawn seed comes from the clock and runs to twenty digits, several times the width of this
/// row. It also does not need to be read: the button beside it puts the WHOLE value into the box,
/// which is the only way it is ever meant to be reused. So the display keeps enough of each end to
/// tell one result from another, and the full number rides in the tooltip.
fn short_seed(seed: u64) -> String {
    let s = seed.to_string();
    // Digits are ASCII, so slicing by byte is slicing by character here.
    if s.len() <= 12 {
        s
    } else {
        format!("{}…{}", &s[..6], &s[s.len() - 4..])
    }
}

/// How a train share reads in the dropdown: a percentage, or the word for "no split".
///
/// 100% is spelled out as "off" rather than shown as a number, because a percentage that happens
/// to be the whole period reads as a setting in effect when it is the absence of one.
pub(super) fn train_label(pct: usize) -> String {
    if pct >= 100 {
        t!("analytics.tuner.train_off").to_string()
    } else {
        format!("{pct}%")
    }
}

/// The write controls of the shared toolbar, present only while a strategy is selected.
pub(super) struct ToolbarWrite {
    /// At least one selected target admits a write.
    pub(super) enabled: bool,
    /// "Make a copy" is offered (single selection only).
    pub(super) copy: bool,
    /// Something differs from what is written: Save lights up.
    pub(super) dirty: bool,
    /// Unique changed coins; only the coin axis supplies a count.
    pub(super) changed_coins: usize,
}

/// The shared toolbar's handlers.
pub(super) struct ToolbarActs {
    pub(super) on_copy: Rc<dyn Fn(&mut Window, &mut App)>,
    pub(super) on_save: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// The shared toolbar of the tuner card, free of the view so a layout probe can render it.
///
/// Args:
///     kind: The axis; it suffixes the element ids.
///     title: Card title.
///     status: A short muted word after the title, such as "Loading…" while the card's
///         figures are being read. In the title row, it changes no height below it: shown
///         inside the card it pushed every row under it down and back on each read.
///     write: Make a copy / Save, `None` without a selected strategy.
///     acts: Handlers.
///     cx: App, for scale and text.
///
/// Returns:
///     The toolbar row.
pub(super) fn toolbar_el(
    kind: TunerKind,
    title: String,
    status: Option<String>,
    write: Option<&ToolbarWrite>,
    acts: &ToolbarActs,
    cx: &App,
) -> AnyElement {
    let k = match kind {
        TunerKind::Filter => "f",
        TunerKind::Time => "t",
        TunerKind::Coins => "c",
        TunerKind::Ticks(_) => "x",
    };
    let mut header = h_flex()
        .w_full()
        // Pinned above the scrollable rows in both tuner panels — must not shrink.
        .flex_none()
        .px(design::ui_px(cx, 12.0))
        .py(design::ui_px(cx, 8.0))
        .items_center()
        .flex_wrap()
        .gap(design::ui_px(cx, 6.0))
        // Title, round-label and the copy/save buttons are all prose; this toolbar carries
        // no data value of its own.
        .font_family(design::ui_font())
        .debug_selector(move || format!("tun-toolbar-{k}"))
        // Let the title yield before the hosting card clips the trailing controls.
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .items_baseline()
                .gap(design::ui_px(cx, 8.0))
                .text_size(design::t_title(cx))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title)
                .children(status.map(|status| {
                    div()
                        .flex_none()
                        .debug_selector(move || format!("tun-status-{k}"))
                        .text_size(design::t_caption(cx))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(moon(MoonPalette::active(cx).text_muted))
                        .child(status)
                })),
        );
    if let Some(write) = write {
        if write.copy {
            let on_copy = acts.on_copy.clone();
            header = header.child(
                div()
                    .flex_none()
                    .debug_selector(move || format!("tun-copy-{k}"))
                    .child(
                        MoonButton::new(SharedString::from(format!("tun-copy-{k}")))
                            .variant(MoonButtonVariant::Soft)
                            .label(t!("analytics.tuner.copy_btn").to_string())
                            .disabled(!write.enabled)
                            .on_click(move |_, window, app| on_copy(window, app))
                            .render(),
                    ),
            );
        }
        let on_save = acts.on_save.clone();
        header = header.child(
            div()
                .flex()
                .items_center()
                .gap(design::ui_px(cx, 4.0))
                .flex_none()
                .debug_selector(move || format!("tun-save-{k}"))
                .child(
                    MoonButton::new(SharedString::from(format!("tun-save-{k}")))
                        .variant(if kind == TunerKind::Coins && write.dirty {
                            MoonButtonVariant::Blue
                        } else if write.dirty {
                            MoonButtonVariant::Amber
                        } else {
                            MoonButtonVariant::Soft
                        })
                        .label(t!("analytics.tuner.save_btn").to_string())
                        .disabled(!write.enabled || (kind == TunerKind::Coins && !write.dirty))
                        .on_click(move |_, window, app| on_save(window, app))
                        .render(),
                )
                .when(kind == TunerKind::Coins && write.changed_coins > 0, |el| {
                    el.child(
                        div().debug_selector(|| "tun-save-c-count".into()).child(
                            MoonTag::info()
                                .variant(moon_ui::MoonTagVariant::Soft)
                                .compact(true)
                                .mono(true)
                                .count(write.changed_coins.to_string()),
                        ),
                    )
                }),
        );
    }
    header.into_any_element()
}

/// Search state needed to paint the production filter controls without a view.
pub(super) struct FilterControlModel {
    pub(super) running: bool,
    pub(super) stopping: Option<bool>,
    pub(super) compose: bool,
}

/// Existing per-axis operations supplied by the host, also usable by layout probes.
pub(super) struct FilterControlActs {
    pub(super) one: Rc<dyn Fn(&mut Window, &mut App)>,
    pub(super) run: Rc<dyn Fn(&mut Window, &mut App)>,
    pub(super) stop: Rc<dyn Fn(&mut Window, &mut App)>,
}

/// The frame every suggestion row shares: pinned above the scrollable rows, caption-sized.
///
/// The caption, status text and buttons it hosts are prose, so the frame carries
/// `ui_font()` for the whole row; the restart/min-trades input boxes are parameter values
/// and force `mono()` back on themselves individually.
fn config_row_frame(cx: &App) -> Div {
    h_flex()
        .w_full()
        // Pinned above the scrollable rows — must not shrink.
        .flex_none()
        .px(design::ui_px(cx, 12.0))
        .pb(design::ui_px(cx, 6.0))
        .items_center()
        .flex_wrap()
        .gap(design::ui_px(cx, 6.0))
        .text_size(design::t_body(cx))
        .font_family(design::ui_font())
}

/// Paint the real filter settings and run row; the host owns all search behavior.
pub(super) fn filter_controls_el(
    input: &Entity<MoonInputState>,
    settings: AnyElement,
    round: AnyElement,
    model: &FilterControlModel,
    acts: &FilterControlActs,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let running = model.running;
    let stopping = model.stopping;
    let one = acts.one.clone();
    let run = acts.run.clone();
    let stop = acts.stop.clone();
    let settings_row = config_row_frame(cx)
        .child(cfg_label(t!("analytics.tuner.iters").to_string(), p))
        .child(
            div()
                .w(design::font_w_px(cx, 46.0))
                .flex_none()
                .font_family(design::mono())
                .child(crate::analytics::tuner::number_input(
                    input,
                    MoonInput::new(SharedString::from("tun-cfg-it-f"))
                        .state(input)
                        .size(design::INPUT_SIZE),
                    cx,
                )),
        )
        .child(settings)
        .child(div().flex_1())
        .child(round);
    let controls = config_row_frame(cx)
        .debug_selector(|| "tuner-run-f".into())
        .justify_end()
        .when_some(stopping, |el, stopping| {
            el.child(
                div().flex_none().child(
                    MoonButton::new(SharedString::from("tun-suggest-stop-f"))
                        .variant(MoonButtonVariant::Soft)
                        .label(if stopping {
                            t!("analytics.tuner.stopping").to_string()
                        } else {
                            t!("analytics.tuner.stop").to_string()
                        })
                        .disabled(stopping)
                        .on_click(move |_, window, app| stop(window, app))
                        .render(),
                ),
            )
        })
        // Search controls share one run band; write authority remains in the toolbar.
        .child(
            div().flex_none().child(
                MoonButton::new(SharedString::from("tun-suggest-one-f"))
                    .variant(MoonButtonVariant::Soft)
                    .label(t!("analytics.tuner.suggest_one").to_string())
                    .disabled(running)
                    .on_click(move |_, window, app| one(window, app))
                    .render(),
            ),
        )
        .child(
            div().flex_none().child(
                MoonButton::new(SharedString::from("tun-suggest-run-f"))
                    .variant(MoonButtonVariant::Blue)
                    // The label carries the mode, because the two searches answer different
                    // questions and take very different amounts of time. One button whose
                    // meaning is silently switched by a checkbox two clicks away is how a user
                    // ends up waiting minutes for what usually took half a second.
                    .label(if model.compose {
                        t!("analytics.tuner.compose_run").to_string()
                    } else {
                        t!("analytics.tuner.suggest_run").to_string()
                    })
                    .disabled(running)
                    .on_click(move |_, window, app| run(window, app))
                    .render(),
            ),
        );
    v_flex()
        .w_full()
        .flex_none()
        .child(settings_row)
        .child(controls)
        .into_any_element()
}

impl AnalyticsView {
    /// The Parameters title and Copy/Save controls, bound to each axis' existing actions.
    pub(super) fn shell_toolbar(
        &self,
        kind: TunerKind,
        title: String,
        cx: &Context<Self>,
    ) -> AnyElement {
        // Render write controls for a retained anchor, but enable them only when the action
        // authority admits at least one selected target.
        let write = self.sel_strategy.is_some().then(|| ToolbarWrite {
            changed_coins: if kind == TunerKind::Coins {
                self.coins.changed_count()
            } else {
                0
            },
            enabled: self.visible_target_count(self.action_core_ids()) > 0
                && self.axis_write_ready(kind, cx),
            // Copy is single-target only — hidden in multi-select (many addressees, no
            // per-target preview); bulk Save is the multi path.
            copy: !self.is_multi(),
            // "Save" lights up amber when there is something to write (filter
            // thresholds OR a time schedule that differs from the current one).
            // Works for both axes; the action is dispatched by `kind`.
            dirty: match kind {
                TunerKind::Filter => self.save_dirty(),
                TunerKind::Time => self.time_tuner.is_dirty(),
                // The list differs from what the strategies hold — the same condition
                // the coin table's "changed" badge and its Revert button read.
                TunerKind::Coins => self.coins.has_changes(),
                // Entry/Exit supplies its guarded callbacks through parameters_header.
                TunerKind::Ticks(_) => false,
            },
        });
        let view = cx.entity();
        let acts = ToolbarActs {
            on_copy: Rc::new({
                let view = view.clone();
                move |window: &mut Window, app: &mut App| {
                    view.update(app, |this, cx| {
                        // One "copy" for all axes: axis changes → a NEW strategy.
                        match kind {
                            TunerKind::Filter => this.open_copy_dialog(window, cx),
                            TunerKind::Time => this.time_open_copy_dialog(window, cx),
                            TunerKind::Coins => this.coins_open_copy_dialog(window, cx),
                            TunerKind::Ticks(_) => {} // The tape-replay axes supply their own inline-consent callbacks.
                        }
                        cx.notify();
                    });
                }
            }),
            on_save: Rc::new(move |_: &mut Window, app: &mut App| {
                view.update(app, |this, cx| {
                    match kind {
                        TunerKind::Filter => this.open_save_dialog(cx),
                        TunerKind::Time => this.time_open_save_dialog(cx),
                        TunerKind::Coins => this.coins_open_save_dialog(cx),
                        TunerKind::Ticks(_) => {} // The tape-replay axes supply their own inline-consent callbacks.
                    }
                    cx.notify();
                });
            }),
        };
        toolbar_el(kind, title, None, write.as_ref(), &acts, cx)
    }

    /// Bind the mode option to the original draft invalidation, outside the write header.
    fn shell_round_option(&self, kind: TunerKind, cx: &Context<Self>) -> AnyElement {
        let (id, checked) = match kind {
            TunerKind::Filter => ("tun-round-f", self.tuner.round_results),
            TunerKind::Time => ("tun-round-t", self.time_tuner.round_results),
            TunerKind::Coins | TunerKind::Ticks(_) => return div().into_any_element(),
        };
        let view = cx.entity();
        div()
            .flex_none()
            .child(
                MoonCheckbox::new(id)
                    .label(t!("analytics.tuner.round_lbl").to_string())
                    .checked(checked)
                    .on_change(move |on: &bool, _, app| {
                        view.update(app, |this, cx| {
                            match kind {
                                TunerKind::Filter => {
                                    this.tuner.round_results = *on;
                                    this.tuner.invalidate_suggest();
                                }
                                TunerKind::Time => {
                                    this.time_tuner.round_results = *on;
                                    this.time_tuner.invalidate_suggest();
                                }
                                TunerKind::Coins | TunerKind::Ticks(_) => {}
                            }
                            cx.notify();
                        });
                    }),
            )
            .into_any_element()
    }

    /// The suggestion row of the tuner card, branched per axis.
    ///
    /// Explicit branches rather than one parametrized row: the axes no longer hold the same
    /// controls, and a shared row is precisely how the time sweep would acquire a Stop button
    /// that stops nothing.
    pub(super) fn shell_config_row(
        &mut self,
        kind: TunerKind,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match kind {
            TunerKind::Filter => self.filter_config_row(p, window, cx),
            TunerKind::Time => self.time_config_row(p, window, cx),
            // The coin axis does not draw this row yet — its own controls arrive with the
            // selection metrics. Answering here keeps the match exhaustive rather than letting a
            // fourth axis compile into a silent default.
            TunerKind::Ticks(axis) => self.ticks_config_row(axis, p, window, cx),
            TunerKind::Coins => div().into_any_element(),
        }
    }

    /// Build the same persisted training-share selector for either fitting mode.
    fn train_dropdown(&self, kind: TunerKind, cx: &Context<Self>) -> AnyElement {
        let train_pct = match kind {
            TunerKind::Time => self.time_tuner.train_pct,
            _ => self.tuner.train_pct,
        };
        let tr_view = cx.entity();
        super::split::train_dropdown_el(
            kind,
            train_pct,
            move |app, n| {
                tr_view.update(app, |this, cx| {
                    if kind == TunerKind::Time {
                        this.time_tuner.train_pct = n;
                        this.time_tuner.invalidate_suggest();
                        this.persist_setting(cx, |l| &mut l.analytics_time_train, Some(n as u32));
                    } else {
                        this.tuner.train_pct = n;
                        this.tuner.invalidate_suggest();
                        this.persist_tuner_train(cx);
                    }
                    cx.notify();
                });
            },
            cx,
        )
    }

    /// The "By filter" suggestion row: restarts, the settings gear, Stop, Search, and the
    /// full-width status band above them.
    ///
    /// Only the restart count stays inline. The rest sit behind the gear because this card is
    /// laid out at a fixed narrow width, and a row that cannot wrap has to spend its space on the
    /// controls that are used every run rather than on the ones set once.
    fn filter_config_row(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let running = self.tuner.sugg.is_running();
        // Only the joint search can be stopped; `Some(true)` means the stop is already in flight.
        let stopping = self
            .tuner
            .sugg
            .joint_run()
            .map(|(handle, _)| handle.is_cancelled());
        let status = self.filter_search_status_band(p, cx);
        let it_input =
            self.shell_cfg_input(TunerKind::Filter, CfgInput::Restarts, "100", window, cx);
        // `MoonPopover` holds its content eagerly, so building it while the popover is shut costs
        // two menus, a dozen locale lookups and their closures on EVERY frame — and this panel
        // repaints several times a second for the whole of a running search. Closed, the gear is
        // all there is to draw.
        let settings = self.filter_search_settings(p, window, cx);
        let round = self.shell_round_option(TunerKind::Filter, cx);
        let view = cx.entity();
        let one = view.clone();
        let run = view.clone();
        let acts = FilterControlActs {
            one: Rc::new(move |_, app| {
                one.update(app, |this, cx| {
                    if !this.tuner.sugg.is_running() {
                        this.suggest_one_into_v1(cx);
                        cx.notify();
                    }
                })
            }),
            run: Rc::new(move |_, app| {
                run.update(app, |this, cx| {
                    if !this.tuner.sugg.is_running() {
                        this.suggest_into_v1(cx);
                        cx.notify();
                    }
                })
            }),
            stop: Rc::new(move |_, app| view.update(app, |this, cx| this.stop_suggest_into_v1(cx))),
        };
        let model = FilterControlModel {
            running,
            stopping,
            compose: self.tuner.compose,
        };
        v_flex()
            .w_full()
            .flex_none()
            .child(filter_controls_el(
                &it_input, settings, round, &model, &acts, p, cx,
            ))
            .children(status)
            .into_any_element()
    }

    /// The live search-status band of the "By filter" suggestion row.
    ///
    /// Idle and the blocking single-field overlay render nothing, so the controls keep the height
    /// they already had. Every other state is a full-width band: the Parameters card is a fixed
    /// 470-unit column, and sharing leftover with "Подобрать состав" is what clipped
    /// `шаг 2 · вариант…` mid-word at ordinary Analytics width.
    ///
    /// Head facts are `flex_none` children of this band; the tail is one `overflow_hidden` box.
    /// LTR clipping is the priority order. The tooltip is built from the same facts, so a clipped
    /// tail stays recoverable. A finished joint run that was live across a report-axis adoption
    /// appends that note and takes the warning tone. A running search does not: its progress
    /// caption already owns the band.
    ///
    /// Args:
    ///     p: Active MoonUI palette.
    ///     cx: Analytics view context, for density-tier sizes.
    ///
    /// Returns:
    ///     The status band, or `None` while the row should stay quiet.
    fn filter_search_status_band(&self, p: MoonPalette, cx: &Context<Self>) -> Option<AnyElement> {
        let mut facts = status_facts(search_status_view(&self.tuner.sugg));
        note_axis_move(&mut facts, &self.tuner.sugg);
        if facts.essential.is_empty() && facts.tail.is_empty() {
            return None;
        }
        let color = status_tone_color(facts.tone, p);
        let tip = status_tooltip(&facts);
        let chip = |text: String| {
            div()
                .flex_none()
                .child(covers::covered_if(facts.tone == StatusTone::Danger, text))
        };
        Some(
            h_flex()
                .id("tun-suggest-status-f")
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .px(design::ui_px(cx, 12.0))
                .pb(design::ui_px(cx, 4.0))
                .items_center()
                .gap(design::ui_px(cx, 6.0))
                .text_size(design::t_caption(cx))
                .text_color(moon(color))
                .font_family(design::ui_font())
                .tooltip(crate::panels::common::text_tooltip(tip))
                .children(facts.essential.into_iter().map(chip))
                .child(
                    h_flex()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .items_center()
                        .gap(design::ui_px(cx, 6.0))
                        .children(facts.tail.into_iter().map(chip)),
                )
                .into_any_element(),
        )
    }

    /// The "By filter" search settings popover: the knobs that are set once and then left alone.
    ///
    /// It cannot start or stop a search — those stay in the row, reachable at any width.
    ///
    /// The contents are built ONLY while it is open. `MoonPopover` takes its content eagerly, so
    /// a shut popover would otherwise rebuild two menus, their closures and a dozen locale
    /// lookups on every frame — and this panel repaints several times a second for the whole of
    /// a running search, which is exactly when nobody is looking at these knobs.
    ///
    /// Args:
    ///     p: Active Moon palette.
    ///     window: Window that owns the popover layers.
    ///     cx: Analytics view context.
    ///
    /// Returns:
    ///     The controlled settings popover and its gear trigger.
    fn filter_search_settings(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.tuner.sugg_cfg_open;
        let content = open.then(|| self.filter_settings_content(p, window, cx));
        let entity = cx.entity();
        let mut popover = MoonPopover::new("tun-cfg-popover")
            .placement(MoonPopoverPlacement::BottomStart)
            .content_width_font(SETTINGS_POPUP_W)
            .close_on_content_click(false)
            // A `MoonDropdown` menu inside this popover paints in its OWN deferred layer, outside
            // this popover's box, and `on_mouse_down_out` is bounds-based and runs in the CAPTURE
            // phase — so the click that picks an item reads as "outside" and would shut the popover
            // before the pick landed. Until MoonUI suppresses that (see the Popover entry in
            // docs-internal/FORK_BUGS.md), outside-click dismissal has to be off here; the ✕ and the
            // gear are the dismissal paths.
            .overlay_closable(false)
            .open(open)
            .on_open_change(move |open, _window, app| {
                entity.update(app, |this, cx| {
                    this.tuner.sugg_cfg_open = open;
                    cx.notify();
                });
            })
            .trigger(
                MoonButton::new("tun-cfg-gear")
                    .label("⚙")
                    .variant(MoonButtonVariant::Soft)
                    .tooltip(t!("analytics.tuner.cfg_title").to_string())
                    .render(),
            );
        if let Some(content) = content {
            popover = popover.content(content);
        }
        popover.into_any_element()
    }

    /// Build the scroll-bounded, grouped controls shown inside the settings popover.
    ///
    /// Args:
    ///     p: Active Moon palette.
    ///     window: Window supplying input state and the viewport height bound.
    ///     cx: Analytics view context.
    ///
    /// Returns:
    ///     Popup content that remains reachable in the narrowest supported window.
    fn filter_settings_content(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mn_input = self.shell_cfg_input(
            TunerKind::Filter,
            CfgInput::MinTrades,
            &t!("analytics.tuner.auto_ph"),
            window,
            cx,
        );
        let seed_input = self.shell_cfg_input(
            TunerKind::Filter,
            CfgInput::Seed,
            &t!("analytics.tuner.seed_ph"),
            window,
            cx,
        );
        let tr_combo = self.train_dropdown(TunerKind::Filter, cx);
        let edges = self.tuner.edges;
        let ed_view = cx.entity();
        let ed_items = crate::panels::radio_items(
            edge_options().iter().map(|n| {
                (
                    *n,
                    SharedString::from(format!("tun-ed-{n}")),
                    SharedString::from(n.to_string()),
                )
            }),
            edges,
            crate::panels::RadioMark::Highlight,
            move |app, n| {
                ed_view.update(app, |this, cx| {
                    this.tuner.edges = n;
                    this.tuner.invalidate_suggest();
                    this.persist_tuner_edges(cx);
                    cx.notify();
                });
            },
        );
        let ed_combo = MoonDropdown::new(SharedString::from("tun-cfg-ed-f"))
            .label(edges.to_string())
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(64.0, 560.0)
            .items(ed_items);
        let gap = design::ui_px(cx, 6.0);
        let section_gap = design::ui_px(cx, 8.0);
        let label_w = design::font_w_px(cx, 90.0);
        let popup_max_h = px((f32::from(window.viewport_size().height)
            - f32::from(design::ui_px(cx, 24.0)))
        .max(f32::from(design::ui_px(cx, 180.0))));
        let head = h_flex()
            .w_full()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(moon(p.text))
                    .child(t!("analytics.tuner.cfg_title").to_string()),
            )
            .child(
                MoonButton::new("tun-cfg-close")
                    .label("✕")
                    .variant(MoonButtonVariant::Ghost)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tuner.sugg_cfg_open = false;
                        cx.notify();
                    }))
                    .render(),
            );
        let row = |caption: String, body: AnyElement| {
            h_flex()
                .w_full()
                .items_center()
                .gap(gap)
                .child(
                    div()
                        .w(label_w)
                        .flex_none()
                        .text_color(moon(p.text_muted))
                        .child(caption),
                )
                .child(body)
        };
        let section_title = |title: String| {
            div()
                .w_full()
                .pt(design::ui_px(cx, 3.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(moon(p.text_soft))
                .child(title)
        };
        // No padding, background, border or corners here: `MoonPopover` supplies all four, and
        // `content_width_font` treats the number it is given as the width of the CONTENT, adding
        // its own padding and border on top. Drawing a second set inside would both double the
        // chrome and make the real content box narrower than the width declared for it.
        let mut content = v_flex()
            .id("tun-cfg-popup")
            .w_full()
            .max_h(popup_max_h)
            .overflow_y_scroll()
            .gap(gap)
            .text_size(design::t_caption(cx))
            // Title, section headers, row captions and buttons are prose; the min-trades/seed
            // input boxes and the last-seed value force `mono()` back on themselves below.
            .font_family(design::ui_font())
            .child(head)
            .child(section_title(
                t!("analytics.tuner.cfg_search_section").to_string(),
            ))
            .child(row(
                t!("analytics.tuner.min_trades").to_string(),
                div()
                    .w(design::font_w_px(cx, 76.0))
                    .flex_none()
                    .font_family(design::mono())
                    .child(
                        MoonInput::new(SharedString::from("tun-cfg-mn-f"))
                            .state(&mn_input)
                            .size(design::INPUT_SIZE),
                    )
                    .into_any_element(),
            ))
            .child(row(
                t!("analytics.tuner.edges").to_string(),
                div().flex_none().child(ed_combo).into_any_element(),
            ))
            .child(div().mt(section_gap - gap).child(section_title(
                t!("analytics.tuner.cfg_validation_section").to_string(),
            )))
            // Holding trades back is what turns a suggestion from "these ranges fit the past" into
            // a claim that can be checked, so the control sits with the settings and its verdict
            // is printed under the grid rather than hidden in a log line.
            .child(row(
                t!("analytics.tuner.train_share").to_string(),
                div().flex_none().child(tr_combo).into_any_element(),
            ))
            // The composition switch lives here rather than as a second button in the run row:
            // the row is fixed-narrow and spends its width on per-run controls, and two adjacent
            // blue buttons would leave the user guessing which one they want. The mode shows
            // itself on the run button's LABEL instead.
            //
            // No budget means the machine is below the heavy-search bar, and the row is not
            // rendered at all — the feature does not exist there, so there is nothing to explain
            // and nothing greyed out to wonder about.
            .when_some(
                moon_core::db::tuner::threshold_search::composition_budget(),
                |el, budget| {
                    // Interpolation keeps the help aligned with the search budget.
                    let help = SharedString::from(
                        t!("analytics.tuner.compose_help", seeds = budget.seed_groups).to_string(),
                    );
                    let metrics = compose_budget_labels(&budget, iters_of(&self.tuner.iters));
                    el.child(
                        // One contained block makes the mode, its short explanation, and its real
                        // work budget read as one setting instead of an unrelated checkbox plus a
                        // wrapped diagnostic sentence.
                        v_flex()
                            .id("tun-cfg-compose-help")
                            .w_full()
                            .gap(gap)
                            .p(design::ui_px(cx, 8.0))
                            .rounded(design::ui_px(cx, 6.0))
                            .border_1()
                            .border_color(moon(p.border))
                            .bg(moon_alpha(p.panel_high, 0.32))
                            .tooltip(crate::panels::common::text_tooltip(help))
                            .child(
                                MoonCheckbox::new(SharedString::from("tun-cfg-compose-f"))
                                    .label(t!("analytics.tuner.compose_toggle").to_string())
                                    .description(t!("analytics.tuner.compose_short").to_string())
                                    .checked(self.tuner.compose)
                                    // `on_change` hands the callback an `&mut App`, not a
                                    // `Context`, so this is one of the call sites where a
                                    // `cx.listener` does not fit.
                                    .on_change({
                                        let view = cx.entity();
                                        move |checked: &bool, _w, app| {
                                            let on = *checked;
                                            view.update(app, |this, cx| {
                                                this.tuner.compose = on;
                                                // The two searches answer different questions,
                                                // so a suggestion made by one is not a
                                                // suggestion by the other.
                                                this.tuner.invalidate_suggest();
                                                this.persist_tuner_compose(cx);
                                                cx.notify();
                                            });
                                        }
                                    }),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .flex_wrap()
                                    .gap(design::ui_px(cx, 4.0))
                                    .children(
                                        metrics
                                            .map(|label| MoonTag::new().mono(false).child(label)),
                                    ),
                            ),
                    )
                },
            )
            .child(div().mt(section_gap - gap).child(section_title(
                t!("analytics.tuner.cfg_repeat_section").to_string(),
            )))
            .child(row(
                t!("analytics.tuner.seed").to_string(),
                div()
                    .w(design::font_w_px(cx, 126.0))
                    .flex_none()
                    .font_family(design::mono())
                    .child(
                        MoonInput::new(SharedString::from("tun-cfg-seed-f"))
                            .state(&seed_input)
                            .size(design::INPUT_SIZE),
                    )
                    .into_any_element(),
            ));
        // The seed a finished search actually used, so an interesting result can be pinned and
        // repeated. Without it a search left on "random" is not reproducible even once.
        if let Some(last) = self.tuner.last_seed {
            let full = SharedString::from(last.to_string());
            content = content.child(row(
                t!("analytics.tuner.seed_last").to_string(),
                h_flex()
                    .items_center()
                    .gap(gap)
                    .child(
                        div()
                            .id("tun-cfg-seed-last")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(design::mono())
                            .text_color(moon(p.text_soft))
                            .tooltip(crate::panels::common::text_tooltip_value(full))
                            .child(short_seed(last)),
                    )
                    .child(
                        MoonButton::new("tun-cfg-seed-pin")
                            .label(t!("analytics.tuner.seed_pin").to_string())
                            .variant(MoonButtonVariant::Soft)
                            .on_click(cx.listener(|this, _, _, cx| this.pin_last_seed(cx)))
                            .render(),
                    )
                    .into_any_element(),
            ));
        }
        content.into_any_element()
    }

    /// The "By time" suggestion row: the sweep has one setting and one action.
    fn time_config_row(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mn_input = self.shell_cfg_input(
            TunerKind::Time,
            CfgInput::MinTrades,
            &t!("analytics.tuner.auto_ph"),
            window,
            cx,
        );
        let train = self.train_dropdown(TunerKind::Time, cx);
        super::time::controls::config_row(
            &mn_input,
            train,
            self.time_tuner.sugg_busy,
            self.shell_round_option(TunerKind::Time, cx),
            cx.listener(|this, _, _, cx| {
                this.time_suggest(cx);
                cx.notify();
            }),
            p,
            cx,
        )
    }

    /// A suggestion settings box for the `kind` axis, with a lazy cache in that axis's state.
    pub(super) fn shell_cfg_input(
        &mut self,
        kind: TunerKind,
        which: CfgInput,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<MoonInputState> {
        let id = cfg_input_id(kind, which);
        let cached = match kind {
            TunerKind::Filter => self.tuner.inputs.get(id),
            TunerKind::Time => self.time_tuner.inputs.get(id),
            TunerKind::Ticks(axis) => self.ticks[axis].inputs.get(id),
            TunerKind::Coins => None,
        };
        if let Some(state) = cached.cloned() {
            // The caller translates the hint, so re-apply it: a cached field would otherwise keep
            // the language it was created in. It redraws only when the text actually changed.
            state.update(cx, |st, cx| {
                st.sync_placeholder(placeholder.to_string(), cx)
            });
            return state;
        }
        let value = match (kind, which) {
            (TunerKind::Filter, CfgInput::MinTrades) => self.tuner.min_trades.clone(),
            (TunerKind::Filter, CfgInput::Seed) => self.tuner.seed.clone(),
            (TunerKind::Filter, CfgInput::Restarts) => self.tuner.iters.clone(),
            (TunerKind::Time, CfgInput::MinTrades) => self.time_tuner.min_trades.clone(),
            (TunerKind::Ticks(axis), CfgInput::Restarts) => self.ticks[axis].iters.clone(),
            (TunerKind::Ticks(axis), CfgInput::MinTrades) => self.ticks[axis].min_trades.clone(),
            (TunerKind::Ticks(axis), CfgInput::Seed) => self.ticks[axis].seed.clone(),
            // The time row draws only the minimum-trades box and the coin axis no row at all,
            // so neither has a value for the rest.
            (TunerKind::Time, _) | (TunerKind::Coins, _) => String::new(),
        };
        let ph = placeholder.to_string();
        let state = cx.new(|cx| {
            MoonInputState::new(window, cx)
                .default_value(value)
                .placeholder(ph)
        });
        cx.subscribe_in(
            &state,
            window,
            move |this, state, ev: &MoonInputEvent, window, cx| {
                // Change is committed too: the value takes effect right away on a "Search" click.
                if matches!(
                    ev,
                    MoonInputEvent::Change
                        | MoonInputEvent::Blur
                        | MoonInputEvent::PressEnter { .. }
                ) {
                    let raw = state.read(cx).value().to_string();
                    let value = if matches!(
                        (kind, which, ev),
                        (
                            TunerKind::Filter,
                            CfgInput::Restarts,
                            MoonInputEvent::Blur | MoonInputEvent::PressEnter { .. }
                        )
                    ) {
                        canonical_iters(&raw)
                    } else {
                        raw.clone()
                    };
                    if value != raw {
                        state.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
                    }
                    match (kind, which) {
                        (TunerKind::Filter, CfgInput::MinTrades) => {
                            this.tuner.min_trades = value;
                            this.tuner.invalidate_suggest();
                        }
                        (TunerKind::Filter, CfgInput::Seed) => {
                            this.tuner.seed = value;
                            this.tuner.invalidate_suggest();
                            this.persist_tuner_seed(cx);
                        }
                        (TunerKind::Filter, CfgInput::Restarts) => {
                            this.tuner.iters = value;
                            this.tuner.invalidate_suggest();
                            this.persist_tuner_iters(cx);
                        }
                        (TunerKind::Time, CfgInput::MinTrades) => {
                            this.time_tuner.set_min_trades(value);
                        }
                        (TunerKind::Ticks(axis), CfgInput::Restarts) => {
                            this.ticks[axis].iters = value;
                            this.persist_axis_settings(axis, cx);
                        }
                        (TunerKind::Ticks(axis), CfgInput::MinTrades) => {
                            this.ticks[axis].min_trades = value;
                        }
                        (TunerKind::Ticks(axis), CfgInput::Seed) => {
                            this.ticks[axis].seed = value;
                            this.persist_axis_settings(axis, cx);
                        }
                        (TunerKind::Time, _) | (TunerKind::Coins, _) => {}
                    }
                    if !matches!(ev, MoonInputEvent::Change) {
                        cx.notify();
                    }
                }
            },
        )
        .detach();
        match kind {
            TunerKind::Filter => self.tuner.inputs.insert(id.to_string(), state.clone()),
            TunerKind::Time => self.time_tuner.inputs.insert(id.to_string(), state.clone()),
            TunerKind::Ticks(axis) => self.ticks[axis]
                .inputs
                .insert(id.to_string(), state.clone()),
            TunerKind::Coins => None,
        };
        state
    }

    /// Drop one settings box from its axis' cache, so the next frame builds it from the stored
    /// value — after the value was set from outside the box.
    pub(super) fn shell_forget_cfg_input(&mut self, kind: TunerKind, which: CfgInput) {
        let id = cfg_input_id(kind, which);
        match kind {
            TunerKind::Filter => self.tuner.inputs.remove(id),
            TunerKind::Time => self.time_tuner.inputs.remove(id),
            TunerKind::Ticks(axis) => self.ticks[axis].inputs.remove(id),
            TunerKind::Coins => None,
        };
    }

    /// Copy the seed the last completed search ran with into the seed box, pinning it.
    fn pin_last_seed(&mut self, cx: &mut Context<Self>) {
        let Some(seed) = self.tuner.last_seed else {
            return;
        };
        self.tuner.seed = seed.to_string();
        // Recreate the box so it renders from the START of the value, as `apply_bounds` does.
        self.tuner
            .inputs
            .remove(cfg_input_id(TunerKind::Filter, CfgInput::Seed));
        self.tuner.invalidate_suggest();
        self.persist_tuner_seed(cx);
        cx.notify();
    }

    /// Write one search setting into the saved layout through its dirty-flag drain.
    ///
    /// `pick` names the field. Every setting persists the same way — compare, assign, mark dirty
    /// — so keeping the sequence here prevents later settings from drifting into a subtly
    /// different write path.
    ///
    /// Args:
    ///     cx: GPUI context used to update the backend layout.
    ///     pick: The layout field this setting lives in.
    ///     value: Its normalized value, or `None` where the setting has no usable value.
    pub(super) fn persist_setting<T: PartialEq>(
        &self,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut moon_core::config::WindowLayout) -> &mut T,
        value: T,
    ) {
        self.backend.update(cx, |b, _| {
            let slot = pick(&mut b.layout);
            if *slot != value {
                *slot = value;
                b.layout_dirty = true;
            }
        });
    }

    /// Persist a changed quantile depth.
    fn persist_tuner_edges(&self, cx: &mut Context<Self>) {
        let value = Some(self.tuner.edges as u32);
        self.persist_setting(cx, |l| &mut l.analytics_tuner_edges, value);
    }

    /// Persist the normalized restart count.
    ///
    /// `Change` events must persist because closing the window does not guarantee a blur.
    fn persist_tuner_iters(&self, cx: &mut Context<Self>) {
        let value = Some(iters_of(&self.tuner.iters) as u32);
        self.persist_setting(cx, |l| &mut l.analytics_tuner_iters, value);
    }

    /// Persist the chosen train share.
    fn persist_tuner_train(&self, cx: &mut Context<Self>) {
        let value = Some(self.tuner.train_pct as u32);
        self.persist_setting(cx, |l| &mut l.analytics_tuner_train, value);
    }

    /// Persist the chosen seed.
    ///
    /// Only a usable seed is stored: box text that is not a plain number means "no seed", and
    /// writing it back would reopen the tuner showing a seed no search would honour.
    fn persist_tuner_seed(&self, cx: &mut Context<Self>) {
        let value = persist_seed(&self.tuner.seed);
        self.persist_setting(cx, |l| &mut l.analytics_tuner_seed, value);
    }

    /// Persist which fields take part in the automatic search — the grid checkboxes.
    ///
    /// Always `Some`, never `None`: an empty selection is the user having unchecked everything,
    /// and `None` would restore the default as though no usable preference had been loaded.
    ///
    /// Reachable from `filter`, which is a sibling module rather than a descendant of this one,
    /// hence the wider visibility than the four wrappers above.
    pub(in crate::analytics::tuner) fn persist_tuner_fields(&self, cx: &mut Context<Self>) {
        let value = Some(self.tuner.enabled_cols());
        self.persist_setting(cx, |l| &mut l.analytics_tuner_fields, value);
    }

    /// Persist whether the search composes the field set as well as the thresholds.
    fn persist_tuner_compose(&self, cx: &mut Context<Self>) {
        let value = self.tuner.compose;
        self.persist_setting(cx, |l| &mut l.analytics_tuner_compose, value);
    }
}

/// Colour role of the suggestion-row status, resolved against the palette at render time.
///
/// Kept as a role rather than a resolved colour so [`status_facts`] stays free of the active
/// theme, which is what makes the priority order unit-testable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatusTone {
    /// Running progress and a finished search that found nothing to retain.
    Soft,
    /// A completed search, and the idle/silent states that render no band.
    Muted,
    /// A stopped run, or a quote the figures cannot compare.
    Warn,
    /// A failed read.
    Danger,
}

/// One suggestion-row status split by what may disappear on a narrow card.
struct StatusFacts {
    /// Never clipped: the step of a composition, a short "started" line, all-fields progress.
    essential: Vec<String>,
    /// Clipped from the right; earlier entries survive longer.
    tail: Vec<String>,
    /// Colour role of the whole band.
    tone: StatusTone,
}

/// GPUI-free view of [`SuggestState`] for the status band.
///
/// Pulling the numbers off the handle here keeps [`status_facts`] free of search machinery, so
/// the priority order can be asserted without constructing a running job.
#[derive(Clone)]
enum SearchStatusView {
    /// Nothing to draw.
    Idle,
    /// Joint all-fields search: completed restarts of a known total.
    AllFields { done: usize, total: usize },
    /// Composition before the first stage is published.
    ComposeStarted,
    /// Composition at a published stage. `option` is 1-based, matching the locale string.
    Compose {
        step: usize,
        option: usize,
        total: usize,
    },
    /// A stoppable search finished after cancellation abandoned part of the work.
    Stopped(SuggestWork),
    /// Finished with no suggestion because the scope held fewer trades than the minimum.
    DoneEmpty,
    /// Finished to the end with a caption.
    Done(SuggestWork),
    /// The report database is not ready.
    NotReady,
    /// Quoted money is not comparable as one figure.
    IncomparableQuote,
    /// Any other failed read; the string is the database's own words.
    Failed(String),
}

/// Map a live suggestion state onto the GPUI-free status view.
///
/// Args:
///     sugg: Current "By filter" suggestion state.
///
/// Returns:
///     The numbers and kind the status band will format.
fn search_status_view(sugg: &SuggestState) -> SearchStatusView {
    match sugg {
        SuggestState::Idle => SearchStatusView::Idle,
        // The blocking overlay is this one's progress feedback, so the row stays quiet.
        SuggestState::Running(SuggestJob::SingleField) => SearchStatusView::Idle,
        SuggestState::Running(SuggestJob::AllFields { handle, total, .. }) => {
            SearchStatusView::AllFields {
                done: handle.completed(),
                total: *total,
            }
        }
        // Composition reports where it is, not how far along: how many candidates it will weigh
        // is decided by what it finds, so there is no honest denominator to show. Until the first
        // step publishes one, it says only that it is working. `done` is 0-based inside the
        // handle; the locale counts options from one.
        SuggestState::Running(SuggestJob::Compose { handle, .. }) => match handle.stage() {
            Some((step, done, total)) => SearchStatusView::Compose {
                step,
                option: done + 1,
                total,
            },
            None => SearchStatusView::ComposeStarted,
        },
        SuggestState::Done {
            work,
            stopped: true,
            ..
        } => SearchStatusView::Stopped(*work),
        // A search that ran to the end with nothing to give did not fail: the scope simply holds
        // fewer trades than the minimum a suggestion must retain. Saying "done" here would read as
        // "these are your thresholds", which is the one thing it is not.
        SuggestState::Done { split: None, .. } => SearchStatusView::DoneEmpty,
        SuggestState::Done { work, .. } => SearchStatusView::Done(*work),
        SuggestState::Failed(ReadFail::NotReady) => SearchStatusView::NotReady,
        SuggestState::Failed(ReadFail::IncomparableQuote) => SearchStatusView::IncomparableQuote,
        SuggestState::Failed(e) => SearchStatusView::Failed(e.to_string()),
    }
}

/// Assemble the status band: which facts it states, and the order in which they may clip.
///
/// Args:
///     view: GPUI-free description of the current suggestion state.
///
/// Returns:
///     The essential head and the clip-ordered tail.
fn status_facts(view: SearchStatusView) -> StatusFacts {
    match view {
        SearchStatusView::Idle => StatusFacts {
            essential: Vec::new(),
            tail: Vec::new(),
            tone: StatusTone::Muted,
        },
        SearchStatusView::AllFields { done, total } => StatusFacts {
            essential: vec![
                t!("analytics.tuner.sugg_progress", done = done, total = total).to_string(),
            ],
            tail: Vec::new(),
            tone: StatusTone::Soft,
        },
        SearchStatusView::ComposeStarted => StatusFacts {
            essential: vec![t!("analytics.tuner.compose_started").to_string()],
            tail: Vec::new(),
            tone: StatusTone::Soft,
        },
        SearchStatusView::Compose {
            step,
            option,
            total,
        } => StatusFacts {
            essential: vec![t!("analytics.tuner.compose_progress_step", step = step).to_string()],
            tail: vec![
                t!(
                    "analytics.tuner.compose_progress_option",
                    done = option,
                    total = total
                )
                .to_string(),
            ],
            tone: StatusTone::Soft,
        },
        SearchStatusView::Stopped(work) => StatusFacts {
            essential: Vec::new(),
            tail: vec![search_caption(work, true)],
            tone: StatusTone::Warn,
        },
        SearchStatusView::DoneEmpty => StatusFacts {
            essential: Vec::new(),
            tail: vec![t!("analytics.tuner.sugg_small").to_string()],
            tone: StatusTone::Soft,
        },
        SearchStatusView::Done(work) => StatusFacts {
            essential: Vec::new(),
            tail: vec![search_caption(work, false)],
            tone: StatusTone::Muted,
        },
        SearchStatusView::NotReady => StatusFacts {
            essential: Vec::new(),
            tail: vec![t!("common.db_not_ready").to_string()],
            tone: StatusTone::Danger,
        },
        SearchStatusView::IncomparableQuote => StatusFacts {
            essential: Vec::new(),
            tail: vec![t!("common.incomparable_quote").to_string()],
            tone: StatusTone::Warn,
        },
        SearchStatusView::Failed(detail) => StatusFacts {
            essential: Vec::new(),
            tail: vec![format!("{}: {detail}", t!("analytics.tuner.sugg_failed"))],
            tone: StatusTone::Danger,
        },
    }
}

/// Append the axis-move note when a finished run was live under a re-adopted report axis.
///
/// A running search appends nothing: its progress caption already owns the band, and a note
/// there would fight the spinner for width. The note goes last on the tail, so it clips first;
/// [`status_tooltip`] joins that tail back in when the band clips it.
///
/// Args:
///     facts: Status band about to be drawn.
///     sugg: The suggestion that band is captioning.
fn note_axis_move(facts: &mut StatusFacts, sugg: &SuggestState) {
    if sugg.axis_moved() && matches!(sugg, SuggestState::Done { .. }) {
        facts
            .tail
            .push(t!("analytics.tuner.sugg_axis_moved").to_string());
        facts.tone = StatusTone::Warn;
    }
}

/// Build the recovery text for the whole status band from the facts the row will render.
///
/// Args:
///     facts: The head and tail the band is about to render.
///
/// Returns:
///     The rendered order, essential first, joined by the same middle-dot the locales use.
fn status_tooltip(facts: &StatusFacts) -> String {
    facts
        .essential
        .iter()
        .chain(&facts.tail)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Resolve a status tone against the active palette.
///
/// Args:
///     tone: Colour role from [`status_facts`].
///     p: Active MoonUI palette.
///
/// Returns:
///     Palette colour the band draws in.
fn status_tone_color(tone: StatusTone, p: MoonPalette) -> u32 {
    match tone {
        StatusTone::Soft => p.text_soft,
        StatusTone::Muted => p.text_muted,
        StatusTone::Warn => p.orange,
        StatusTone::Danger => design::danger_color(p),
    }
}

/// The status caption of a finished search, naming the restart information its mode exposes.
///
/// A plain search has one number and always had it. A composition has TWO, and used to show
/// neither: the restart box said 100 000 while each candidate was ranked on a fraction of it, and
/// the caption that could have said so was deliberately blank. Both are named here, in the one
/// place the user looks after a run.
///
/// Args:
///     work: The restart figures in the shape this run's own mode has.
///     stopped: Whether cancellation abandoned part of the requested work.
///
/// Returns:
///     The localized caption for this run.
fn search_caption(work: SuggestWork, stopped: bool) -> String {
    match work {
        SuggestWork::Plain { completed } if stopped => {
            t!("analytics.tuner.sugg_stopped", rounds = completed).to_string()
        }
        SuggestWork::Plain { completed } => {
            t!("analytics.tuner.sugg_done", rounds = completed).to_string()
        }
        SuggestWork::Composed {
            ranking_per_candidate,
            completed_units,
        } if stopped => t!(
            "analytics.tuner.compose_stopped_units",
            ranking = ranking_per_candidate,
            units = completed_units
        )
        .to_string(),
        SuggestWork::Composed {
            ranking_per_candidate,
            completed_units,
        } => t!(
            "analytics.tuner.compose_done_units",
            ranking = ranking_per_candidate,
            units = completed_units
        )
        .to_string(),
    }
}

/// Compact labels for the composition work budget shown inside its setting block.
///
/// Args:
///     budget: The same machine budget that allowed the composition block to render.
///     restarts: The restart count currently in the user's own box.
///
/// Returns:
///     Localized field-count, adaptive-beam, seed-group, fold-count and ranking-budget labels.
fn compose_budget_labels(
    budget: &moon_core::db::tuner::threshold_search::ComposeBudget,
    restarts: usize,
) -> [String; 5] {
    [
        t!(
            "analytics.tuner.compose_budget_fields",
            n = budget.max_fields
        )
        .to_string(),
        t!(
            "analytics.tuner.compose_budget_beam",
            from = budget.beam_width_min,
            to = budget.beam_width_max
        )
        .to_string(),
        t!(
            "analytics.tuner.compose_budget_seeds",
            n = budget.seed_groups
        )
        .to_string(),
        t!("analytics.tuner.compose_budget_folds", n = budget.folds).to_string(),
        // The one label that depends on what the user typed, and the one they could not otherwise
        // discover: ranking is where the field set is CHOSEN, and it never gets the full count.
        t!(
            "analytics.tuner.compose_budget_ranking",
            n = budget.ranking_restarts(restarts),
            total = restarts
        )
        .to_string(),
    ]
}

#[cfg(test)]
mod tests;
