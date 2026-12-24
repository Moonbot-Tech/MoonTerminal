//! The settings of the "Entry/Exit" axis, laid out as "By filter" lays out its own: the search
//! row keeps the restart count inline and puts the rest behind the settings popover; live
//! status and Stop belong to the summary card. Model settings sit behind their own popover in the deal
//! table's head, beside the ✓ column they decide.
//!
//! The split follows what each setting changes. A search setting changes what the search looks
//! at and how hard; the entry method changes how a VARIANT is replayed, never the ✓ of the fact
//! (the verdict replays the corridor model on the trade's own settings), so it sits with the
//! search too. A model setting — a latency, a clock, a window, a tolerance — changes the replay
//! of every trade, the fact's included, so committing one judges the whole table again
//! (`ticks_replay_again`).
//!
//! Every setting persists (`WindowLayout::analytics_ticks`) but the minimum trades, which the
//! filter axis does not keep either.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonCheckbox, MoonDropdown, MoonInput,
    MoonInputEvent, MoonInputState, MoonPalette, MoonPopover, MoonPopoverPlacement, h_flex, v_flex,
};
use rust_i18n::t;

use super::super::super::AnalyticsView;
use super::super::shell::{CfgInput, train_label};
use super::axis::TicksAxis;
use super::model_cfg::{self, MODEL_FIELDS, ModelField, Section, field_text, parse_field};
use super::state::{DEFAULT_GATE_PCT, SuggState, TicksState};
use crate::design;
use crate::design::moon;
use moon_core::db::tuner::ticks::{EntryMethod, ModelSettings};

/// Content width of the two popovers, before the font scale and the component's own padding.
const POPUP_W: f32 = 270.0;

/// Width of a settings row's caption, font-scaled px.
const LABEL_W: f32 = 150.0;

/// Width of a settings row's number box, font-scaled px.
const FIELD_W: f32 = 76.0;

/// Width of the seed's box, font-scaled px: what the caption and the gap leave of [`POPUP_W`].
const SEED_W: f32 = 115.0;

/// The input-box cache key of one model setting.
fn model_input_id(field: &ModelField) -> String {
    format!("m:{}", field.id)
}

/// The locale key of an entry method's name, and of its one-line account.
fn method_keys(method: EntryMethod) -> (&'static str, &'static str) {
    match method {
        EntryMethod::Model => (
            "analytics.ticks.method_model",
            "analytics.ticks.method_model_help",
        ),
        EntryMethod::Shift => (
            "analytics.ticks.method_shift",
            "analytics.ticks.method_shift_help",
        ),
    }
}

/// Owned captions and availability for the view-free search controls.
pub(in crate::analytics::tuner) struct PickBarModel {
    pub one_enabled: bool,
    pub all_enabled: bool,
    pub one_tip: String,
    pub all_tip: String,
    pub all_label: String,
}
/// Search callbacks supplied by the host, without entity reads during paint.
pub(in crate::analytics::tuner) struct PickBarActs {
    pub one: std::rc::Rc<dyn Fn(&mut Window, &mut App)>,
    pub all: std::rc::Rc<dyn Fn(&mut Window, &mut App)>,
}
/// Stack settings above a wrapping run row without wrapping the vertical stack into columns.
pub(in crate::analytics::tuner) fn pick_bar_el(
    model: &PickBarModel,
    input: Entity<MoonInputState>,
    settings: AnyElement,
    acts: &PickBarActs,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let one = acts.one.clone();
    let all = acts.all.clone();
    v_flex()
        .id("an-ticks-pick-bar")
        .debug_selector(|| "an-ticks-pick-bar".to_string())
        .w_full()
        .min_w_0()
        .flex_none()
        .px(design::ui_px(cx, 12.0))
        .pb(design::ui_px(cx, 6.0))
        .items_start()
        .gap(design::ui_px(cx, 6.0))
        .text_size(design::t_caption(cx))
        .font_family(design::ui_font())
        .child(
            h_flex()
                .flex_none()
                .items_center()
                .gap(design::ui_px(cx, 6.0))
                .child(
                    div()
                        .text_color(moon(p.text_muted))
                        .child(t!("analytics.ticks.pick.starts").to_string()),
                )
                .child(
                    div()
                        .w(design::font_w_px(cx, 46.0))
                        .flex_none()
                        .font_family(design::mono())
                        .child(
                            MoonInput::new("tun-cfg-it-x")
                                .state(&input)
                                .size(design::INPUT_SIZE),
                        ),
                )
                .child(settings),
        )
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .justify_end()
                .debug_selector(|| "tuner-run-x".into())
                .gap(design::ui_px(cx, 6.0))
                .child(
                    div()
                        .id("tun-suggest-one-x-box")
                        .debug_selector(|| "tun-suggest-one-x-box".to_string())
                        .flex_none()
                        .tooltip(crate::panels::common::text_tooltip(model.one_tip.clone()))
                        .child(
                            MoonButton::new("tun-suggest-one-x")
                                .size(MoonButtonSize::density(cx))
                                .mono(false)
                                .variant(MoonButtonVariant::Soft)
                                .label(t!("analytics.ticks.pick.one").to_string())
                                .disabled(!model.one_enabled)
                                .on_click(move |_, window, app| one(window, app))
                                .render(),
                        ),
                )
                .child(
                    div()
                        .id("tun-suggest-run-x-box")
                        .debug_selector(|| "tun-suggest-run-x-box".to_string())
                        .flex_none()
                        .tooltip(crate::panels::common::text_tooltip(model.all_tip.clone()))
                        .child(
                            MoonButton::new("tun-suggest-run-x")
                                .size(MoonButtonSize::density(cx))
                                .mono(false)
                                .variant(MoonButtonVariant::Blue)
                                .label(model.all_label.clone())
                                .disabled(!model.all_enabled)
                                .on_click(move |_, window, app| all(window, app))
                                .render(),
                        ),
                ),
        )
        .into_any_element()
}

impl AnalyticsView {
    /// Bind the wrapping bar to the cached restart input and existing search operations.
    pub(in crate::analytics::tuner) fn ticks_config_row(
        &mut self,
        axis: TicksAxis,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let running = matches!(self.ticks[axis].sugg, SuggState::Running { .. });
        let too_few = self.ticks[axis].search_too_few().is_some()
            || !axis.ready()
            || self.ticks[axis].tapes.is_counting()
            || self.ticks[axis].tapes.is_loading_fives();
        // Until the selected strategies' deals are read and judged by their tape stage there is
        // no sample to search, and "too few" cannot say so yet; a reload of the same scope keeps
        // the buttons (`sample_ready`).
        let loaded = self.ticks[axis].sample_ready();
        let placeholder = super::variants::DEFAULT_RESTARTS.to_string();
        let input = self.shell_cfg_input(axis.kind(), CfgInput::Restarts, &placeholder, window, cx);
        let settings = self.ticks_search_settings(axis, p, window, cx);
        let (one_tip, mut all_tip) = self.ticks_search_tips(axis);
        if let Some(estimate) = self.ticks_estimate_tip(axis) {
            all_tip.push_str(&format!("\n\n{estimate}"));
        }
        let model = PickBarModel {
            one_enabled: loaded
                && !running
                && !too_few
                && self.ticks[axis].active_field().is_some(),
            all_enabled: loaded && !running && !too_few,
            one_tip,
            all_tip,
            all_label: super::estimate::pick_all_label(
                self.ticks_estimate_time_text(axis).as_deref(),
            ),
        };
        let view = cx.entity();
        let one = view.clone();
        let acts = PickBarActs {
            one: std::rc::Rc::new(move |window, app| {
                one.update(app, |this, cx| this.ticks_suggest_one(axis, window, cx))
            }),
            all: std::rc::Rc::new(move |window, app| {
                view.update(app, |this, cx| this.ticks_suggest(axis, window, cx))
            }),
        };
        pick_bar_el(&model, input, settings, &acts, p, cx)
    }

    /// The search settings popover and its gear. Built only while open, as the filter's is:
    /// `MoonPopover` takes its content eagerly, and the panel repaints through a whole search.
    fn ticks_search_settings(
        &mut self,
        axis: TicksAxis,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.ticks[axis].sugg_cfg_open;
        let content = open.then(|| self.ticks_search_settings_content(axis, p, window, cx));
        let entity = cx.entity();
        let mut popover = MoonPopover::new("tun-cfg-popover-x")
            .placement(MoonPopoverPlacement::BottomStart)
            .content_width_font(POPUP_W)
            .close_on_content_click(false)
            // A dropdown inside paints in its own layer, and the outside-click test would shut
            // the popover before the pick landed (docs-internal/FORK_BUGS.md, Popover); the ✕ and
            // the gear close it.
            .overlay_closable(false)
            .open(open)
            .on_open_change(move |open, _window, app| {
                entity.update(app, |this, cx| {
                    this.ticks[axis].sugg_cfg_open = open;
                    cx.notify();
                });
            })
            .trigger(
                MoonButton::new("tun-cfg-gear-x")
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

    fn ticks_search_settings_content(
        &mut self,
        axis: TicksAxis,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mn_input = self.shell_cfg_input(
            axis.kind(),
            CfgInput::MinTrades,
            &t!("analytics.tuner.auto_ph"),
            window,
            cx,
        );
        let seed_input = self.shell_cfg_input(
            axis.kind(),
            CfgInput::Seed,
            &t!("analytics.tuner.seed_ph"),
            window,
            cx,
        );
        let passes_input = self.ticks_text_input(
            axis,
            "x-cfg-passes",
            self.ticks[axis].passes.clone(),
            moon_core::db::tuner::ticks::search::DEFAULT_MAX_PASSES.to_string(),
            |ticks, value| ticks.passes = value,
            window,
            cx,
        );
        let gate_input = self.ticks_text_input(
            axis,
            "x-cfg-gate",
            self.ticks[axis].gate_pct.clone(),
            DEFAULT_GATE_PCT.to_string(),
            |ticks, value| ticks.gate_pct = value,
            window,
            cx,
        );
        // The ranges' placeholders follow the steps on Enter or when the box loses focus — the
        // box's commit repaints the grid; a search started before takes the steps as typed.
        let steps_input = self.ticks_text_input(
            axis,
            "x-cfg-steps",
            self.ticks[axis].steps.clone(),
            moon_core::db::tuner::ticks::params::range::DEFAULT_STEPS.to_string(),
            |ticks, value| ticks.steps = value,
            window,
            cx,
        );
        let train_pct = self.ticks[axis].train_pct;
        let tr_view = cx.entity();
        let tr_items = crate::panels::radio_items(
            super::super::filter::state::TRAIN_OPTIONS.map(|n| {
                (
                    n,
                    SharedString::from(format!("tun-tr-x-{n}")),
                    SharedString::from(train_label(n)),
                )
            }),
            train_pct,
            crate::panels::RadioMark::Highlight,
            move |app, n| {
                tr_view.update(app, |this, cx| {
                    this.ticks[axis].train_pct = n;
                    this.persist_axis_settings(axis, cx);
                    cx.notify();
                });
            },
        );
        let tr_combo = MoonDropdown::new("tun-cfg-tr-x")
            .label(train_label(train_pct))
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(96.0, 560.0)
            .items(tr_items);
        let screen_toggle = self.ticks_screen_toggle(axis, cx);
        let entry_rows = (axis == TicksAxis::Model).then(|| self.ticks_entry_rows(p, cx));
        let risk_rows = self.ticks_risk_rows(axis, p, window, cx);
        let box_of = |id: &'static str, state: &Entity<MoonInputState>, w: f32| {
            div()
                .w(design::font_w_px(cx, w))
                .flex_none()
                .font_family(design::mono())
                .child(
                    MoonInput::new(SharedString::from(id))
                        .state(state)
                        .size(design::INPUT_SIZE),
                )
                .into_any_element()
        };
        let mut content = popup_frame("tun-cfg-popup-x", window, cx)
            .child(popup_head(
                t!("analytics.tuner.cfg_title").to_string(),
                "tun-cfg-close-x",
                move |this| this.ticks[axis].sugg_cfg_open = false,
                p,
                cx,
            ))
            .child(popup_section(
                t!("analytics.tuner.cfg_search_section").to_string(),
                p,
                cx,
            ))
            .child(popup_row(
                t!("analytics.tuner.min_trades").to_string(),
                None,
                box_of("tun-cfg-mn-x", &mn_input, FIELD_W),
                p,
                cx,
            ))
            .child(popup_row(
                t!("analytics.ticks.cfg_passes").to_string(),
                Some(t!("analytics.ticks.cfg_passes_tip").to_string()),
                box_of("tun-cfg-passes-x", &passes_input, FIELD_W),
                p,
                cx,
            ))
            // The backtest's sample is tapes: there is no share of repeated trades to warn under.
            .children((axis == TicksAxis::Model).then(|| {
                popup_row(
                    t!("analytics.ticks.cfg_gate").to_string(),
                    Some(t!("analytics.ticks.cfg_gate_tip").to_string()),
                    box_of("tun-cfg-gate-x", &gate_input, FIELD_W),
                    p,
                    cx,
                )
            }))
            .child(popup_row(
                t!("analytics.ticks.cfg_steps").to_string(),
                Some(
                    t!(
                        "analytics.ticks.cfg_steps_tip",
                        min = moon_core::db::tuner::ticks::params::range::MIN_STEPS,
                        max = moon_core::db::tuner::ticks::params::range::MAX_STEPS
                    )
                    .to_string(),
                ),
                box_of("tun-cfg-steps-x", &steps_input, FIELD_W),
                p,
                cx,
            ))
            .children(screen_toggle)
            .children(risk_rows)
            .children(entry_rows)
            .child(popup_section(
                t!("analytics.tuner.cfg_validation_section").to_string(),
                p,
                cx,
            ))
            .child(popup_row(
                t!("analytics.tuner.train_share").to_string(),
                None,
                div().flex_none().child(tr_combo).into_any_element(),
                p,
                cx,
            ))
            .child(popup_section(
                t!("analytics.tuner.cfg_repeat_section").to_string(),
                p,
                cx,
            ))
            .child(popup_row(
                t!("analytics.tuner.seed").to_string(),
                None,
                box_of("tun-cfg-seed-x", &seed_input, SEED_W),
                p,
                cx,
            ));
        // The seed the last search ran with, so an interesting answer can be repeated.
        if let Some(last) = self.ticks[axis].last_seed {
            content = content.child(popup_row(
                t!("analytics.tuner.seed_last").to_string(),
                None,
                h_flex()
                    .items_center()
                    .gap(design::ui_px(cx, 6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(design::mono())
                            .text_color(moon(p.text_soft))
                            .child(last.to_string()),
                    )
                    .child(
                        MoonButton::new("tun-cfg-seed-pin-x")
                            .label(t!("analytics.tuner.seed_pin").to_string())
                            .variant(MoonButtonVariant::Soft)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ticks[axis].seed = last.to_string();
                                this.shell_forget_cfg_input(axis.kind(), CfgInput::Seed);
                                this.persist_axis_settings(axis, cx);
                                cx.notify();
                            }))
                            .render(),
                    )
                    .into_any_element(),
                p,
                cx,
            ));
        }
        content.into_any_element()
    }

    /// The entry-point screen of the model's nested search; the backtest runs the entry and the
    /// exit as one and has none.
    fn ticks_screen_toggle(&self, axis: TicksAxis, cx: &mut Context<Self>) -> Option<MoonCheckbox> {
        (axis == TicksAxis::Model).then(|| {
            MoonCheckbox::new("tun-cfg-screen-x")
                .label(t!("analytics.ticks.cfg_screen_entry").to_string())
                .description(t!("analytics.ticks.cfg_screen_entry_help").to_string())
                .checked(self.ticks[axis].screen_entry)
                // `on_change` hands the callback an `&mut App`, not a `Context`.
                .on_change({
                    let view = cx.entity();
                    move |checked: &bool, _w, app| {
                        let on = *checked;
                        view.update(app, |this, cx| {
                            this.ticks[axis].screen_entry = on;
                            this.persist_axis_settings(axis, cx);
                            cx.notify();
                        });
                    }
                })
        })
    }

    /// How the model replays a variant's entry: the method, what it is, and the corridor guard.
    fn ticks_entry_rows(&self, p: MoonPalette, cx: &mut Context<Self>) -> AnyElement {
        let axis = TicksAxis::Model;
        let method = model_cfg::current().entry_method;
        let me_view = cx.entity();
        let me_items = crate::panels::radio_items(
            [EntryMethod::Model, EntryMethod::Shift].map(|m| {
                (
                    m,
                    SharedString::from(format!("tun-me-x-{m:?}")),
                    SharedString::from(t!(method_keys(m).0).to_string()),
                )
            }),
            method,
            crate::panels::RadioMark::Highlight,
            move |app, m| {
                me_view.update(app, |this, cx| this.ticks_set_entry_method(m, cx));
            },
        );
        let me_combo = MoonDropdown::new("tun-cfg-me-x")
            .label(t!(method_keys(method).0).to_string())
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_menu_width(140.0, 560.0)
            .items(me_items);
        v_flex()
            .w_full()
            .gap(design::ui_px(cx, 6.0))
            .child(popup_section(
                t!("analytics.ticks.cfg_entry_section").to_string(),
                p,
                cx,
            ))
            .child(popup_row(
                t!("analytics.ticks.cfg_method").to_string(),
                None,
                div().flex_none().child(me_combo).into_any_element(),
                p,
                cx,
            ))
            .child(
                div()
                    .w_full()
                    .text_color(moon(p.text_muted))
                    .child(t!(method_keys(method).1).to_string()),
            )
            .child(
                MoonCheckbox::new("tun-cfg-corridor-x")
                    .label(t!("analytics.ticks.cfg_keep_corridor").to_string())
                    .description(t!("analytics.ticks.cfg_keep_corridor_help").to_string())
                    .checked(self.ticks[axis].keep_corridor)
                    // `on_change` hands the callback an `&mut App`, not a `Context`.
                    .on_change({
                        let view = cx.entity();
                        move |checked: &bool, _w, app| {
                            let on = *checked;
                            view.update(app, |this, cx| {
                                this.ticks[axis].keep_corridor = on;
                                this.persist_axis_settings(axis, cx);
                                // The switch decides the columns' cut too.
                                this.arm_ticks_variants(cx);
                                cx.notify();
                            });
                        }
                    }),
            )
            .into_any_element()
    }

    /// The model settings popover and its button, for the deal table's head. Built only while
    /// open.
    pub(in crate::analytics::tuner) fn ticks_model_settings(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.ticks.model_cfg_open;
        let content = open.then(|| self.ticks_model_settings_content(p, window, cx));
        let entity = cx.entity();
        let mut popover = MoonPopover::new("an-ticks-model-popover")
            .placement(MoonPopoverPlacement::BottomEnd)
            .content_width_font(POPUP_W)
            .close_on_content_click(false)
            .overlay_closable(false)
            .open(open)
            .on_open_change(move |open, _window, app| {
                entity.update(app, |this, cx| {
                    this.ticks.model_cfg_open = open;
                    cx.notify();
                });
            })
            .trigger(
                MoonButton::new("an-ticks-model-btn")
                    .label(t!("analytics.ticks.model_btn").to_string())
                    .variant(MoonButtonVariant::Soft)
                    .tooltip(t!("analytics.ticks.model_title").to_string())
                    .render(),
            );
        if let Some(content) = content {
            popover = popover.content(content);
        }
        popover.into_any_element()
    }

    fn ticks_model_settings_content(
        &mut self,
        p: MoonPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut content = popup_frame("an-ticks-model-popup", window, cx)
            .child(popup_head(
                t!("analytics.ticks.model_title").to_string(),
                "an-ticks-model-close",
                |this| this.ticks.model_cfg_open = false,
                p,
                cx,
            ))
            // What the model does not know, whatever its settings.
            .child(
                div()
                    .w_full()
                    .text_color(moon(p.text_muted))
                    .child(t!("analytics.ticks.assumptions").to_string()),
            );
        let mut section: Option<Section> = None;
        for field in MODEL_FIELDS {
            if section != Some(field.section) {
                section = Some(field.section);
                content = content.child(popup_section(
                    t!(field.section.title_key()).to_string(),
                    p,
                    cx,
                ));
            }
            let input = self.ticks_model_input(field, window, cx);
            content = content.child(popup_row(
                t!(field.label).to_string(),
                Some(t!(field.tip).to_string()),
                div()
                    .w(design::font_w_px(cx, FIELD_W))
                    .flex_none()
                    .font_family(design::mono())
                    .child(
                        MoonInput::new(SharedString::from(format!("an-ticks-m-{}", field.id)))
                            .state(&input)
                            .size(design::INPUT_SIZE),
                    )
                    .into_any_element(),
                p,
                cx,
            ));
        }
        content
            .children(self.ticks_tail_rows(p, window, cx))
            .child(
                h_flex().w_full().justify_end().child(
                    MoonButton::new("an-ticks-model-reset")
                        .label(t!("analytics.ticks.model_reset").to_string())
                        .variant(MoonButtonVariant::Soft)
                        .disabled(
                            model_cfg::current()
                                == ModelSettings {
                                    entry_method: model_cfg::current().entry_method,
                                    ..ModelSettings::default()
                                },
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.ticks_reset_model(cx)))
                        .render(),
                ),
            )
            .into_any_element()
    }

    /// A plain text box of a search setting, cached in the axis' inputs: every change is taken
    /// at once, as the filter's settings are, and persisted.
    pub(super) fn ticks_text_input(
        &mut self,
        axis: TicksAxis,
        id: &'static str,
        value: String,
        placeholder: String,
        apply: fn(&mut TicksState, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<MoonInputState> {
        if let Some(state) = self.ticks[axis].inputs.get(id) {
            return state.clone();
        }
        let state = cx.new(|cx| {
            MoonInputState::new(window, cx)
                .default_value(value)
                .placeholder(placeholder)
        });
        cx.subscribe_in(
            &state,
            window,
            move |this, state, ev: &MoonInputEvent, _window, cx| {
                if matches!(
                    ev,
                    MoonInputEvent::Change
                        | MoonInputEvent::Blur
                        | MoonInputEvent::PressEnter { .. }
                ) {
                    apply(&mut this.ticks[axis], state.read(cx).value().to_string());
                    this.persist_axis_settings(axis, cx);
                    if !matches!(ev, MoonInputEvent::Change) {
                        cx.notify();
                    }
                }
            },
        )
        .detach();
        self.ticks[axis]
            .inputs
            .insert(id.to_string(), state.clone());
        state
    }

    /// The box of one model setting. Taken on Enter or when the box loses focus, never per
    /// keystroke: each commit judges the whole table again. A value the model cannot take puts
    /// the box back to the setting in force.
    fn ticks_model_input(
        &mut self,
        field: &'static ModelField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<MoonInputState> {
        let id = model_input_id(field);
        if let Some(state) = self.ticks.inputs.get(&id) {
            return state.clone();
        }
        let value = field_text(field, &model_cfg::current());
        let state = cx.new(|cx| MoonInputState::new(window, cx).default_value(value));
        cx.subscribe_in(
            &state,
            window,
            move |this, state, ev: &MoonInputEvent, _window, cx| {
                if !matches!(ev, MoonInputEvent::Blur | MoonInputEvent::PressEnter { .. }) {
                    return;
                }
                let typed = state.read(cx).value().to_string();
                let mut settings = model_cfg::current();
                if let Some(value) = parse_field(&typed) {
                    (field.set)(&mut settings, value);
                    this.ticks_set_model(settings, cx);
                }
                // The box shows the setting in force: the sanitized value, or the old one.
                if typed != field_text(field, &model_cfg::current()) {
                    this.ticks.inputs.remove(&model_input_id(field));
                }
                cx.notify();
            },
        )
        .detach();
        self.ticks.inputs.insert(id, state.clone());
        state
    }

    /// Put model settings in force: persisted, and every row judged again under them.
    fn ticks_set_model(&mut self, settings: ModelSettings, cx: &mut Context<Self>) {
        if model_cfg::replace(settings) {
            self.persist_ticks_settings(cx);
            self.ticks_replay_again(cx);
        }
    }

    /// Switch "recount on request only" (`TicksState::manual_refresh`) and persist it.
    ///
    /// Switched off, what the held card is behind on is caught up at once, through the report
    /// refresh gate: that path keeps a running search going, where a reload by hand would stop
    /// it. The station's filings need nothing here — their generations were left unread, so the
    /// card's next paint reloads for them (`refresh_station_tape`), and the strategy list's
    /// next render recounts its "Tuning" column for whatever moved.
    pub(in crate::analytics::tuner) fn ticks_set_manual_refresh(
        &mut self,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        self.ticks.manual_refresh = on;
        self.persist_ticks_settings(cx);
        if !on {
            if std::mem::take(&mut self.ticks.report_behind) {
                self.ticks.dirty = true;
            }
            self.ticks.tape_behind = false;
            self.request_axis_if_stale(self.strat_mode, cx);
        }
        cx.notify();
    }

    /// Put in force which kinds owe their entry order's life, as the ticks and В1 now say
    /// (`entry_tape.rs`). Only a change of some kind's answer counts — another exit tick, or one
    /// entry field swapped for another of the same kind, judges nothing again. A change judges
    /// every row again and recounts the Fact column with them: none judged under the other
    /// requirement may be carried. A running search keeps the sample it started on: the change
    /// waits for it, and its landing asks again — an answer through `arm_ticks_variants`, a miss
    /// directly. A load still in flight reads the new requirement when its tape stage runs.
    ///
    /// Returns whether a tape stage was started here, whose fold arms the variant columns.
    pub(in crate::analytics::tuner) fn ticks_sync_entry_tape(
        &mut self,
        cx: &mut Context<Self>,
    ) -> bool {
        if matches!(self.ticks.sugg, super::state::SuggState::Running { .. })
            || !super::entry_tape::replace(self.ticks.entry_tape_wanted())
        {
            return false;
        }
        self.ticks.judged_under = None;
        self.ticks.reload_key = None;
        // A load in flight may already have chosen rows to carry under the other requirement.
        self.ticks.entry_tape_moved = true;
        let judged_again = matches!(self.ticks.data, crate::load_state::LoadState::Ready(_));
        self.ticks_replay_again(cx);
        judged_again
    }

    /// Every model setting back to its measured default; the entry method, a search setting,
    /// stays.
    fn ticks_reset_model(&mut self, cx: &mut Context<Self>) {
        let settings = ModelSettings {
            entry_method: model_cfg::current().entry_method,
            ..ModelSettings::default()
        };
        self.ticks.inputs.retain(|id, _| !id.starts_with("m:"));
        self.ticks_set_model(settings, cx);
        cx.notify();
    }

    /// Pick how a variant's entry is replayed. The fact's ✓ does not depend on it, so the
    /// table stays as it is; the variant columns are scored again, and the grid greys out the
    /// fields the method does not read.
    fn ticks_set_entry_method(&mut self, method: EntryMethod, cx: &mut Context<Self>) {
        let settings = ModelSettings {
            entry_method: method,
            ..model_cfg::current()
        };
        if model_cfg::replace(settings) {
            self.persist_ticks_settings(cx);
            self.arm_ticks_variants(cx);
            // The method decides which entry fields a tick admits.
            self.ticks_sync_entry_tape(cx);
        }
        cx.notify();
    }

    /// Write the axis' settings into the saved layout.
    pub(in crate::analytics::tuner) fn persist_axis_settings(
        &self,
        axis: TicksAxis,
        cx: &mut Context<Self>,
    ) {
        let value = Some(self.ticks[axis].saved());
        self.persist_setting(cx, move |l| axis.layout_slot(l), value);
    }

    /// [`Self::persist_axis_settings`] of "Entry/Exit".
    pub(in crate::analytics::tuner) fn persist_ticks_settings(&self, cx: &mut Context<Self>) {
        self.persist_axis_settings(TicksAxis::Model, cx);
    }
}

/// The popovers' scroll-bounded column. No padding, background, border or corners: the popover
/// supplies them (see the filter's settings popover).
fn popup_frame(id: &'static str, window: &Window, cx: &Context<AnalyticsView>) -> Stateful<Div> {
    let max_h = px(
        (f32::from(window.viewport_size().height) - f32::from(design::ui_px(cx, 24.0)))
            .max(f32::from(design::ui_px(cx, 180.0))),
    );
    v_flex()
        .id(id)
        .w_full()
        .max_h(max_h)
        .overflow_y_scroll()
        .gap(design::ui_px(cx, 6.0))
        .text_size(design::t_caption(cx))
        .font_family(design::ui_font())
}

/// A popover's title line with its ✕.
fn popup_head(
    title: String,
    close_id: &'static str,
    close: impl Fn(&mut AnalyticsView) + 'static,
    p: MoonPalette,
    cx: &Context<AnalyticsView>,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .child(
            div()
                .flex_1()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(moon(p.text))
                .child(title),
        )
        .child(
            MoonButton::new(close_id)
                .label("✕")
                .variant(MoonButtonVariant::Ghost)
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this);
                    cx.notify();
                }))
                .render(),
        )
        .into_any_element()
}

/// A section heading inside a popover.
pub(super) fn popup_section(
    title: String,
    p: MoonPalette,
    cx: &Context<AnalyticsView>,
) -> AnyElement {
    div()
        .w_full()
        .pt(design::ui_px(cx, 5.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(moon(p.text_soft))
        .child(title)
        .into_any_element()
}

/// One setting: its caption (with a tooltip when it needs explaining) and its control.
///
/// The caption wraps between words rather than being cut: many end in the value's unit.
pub(super) fn popup_row(
    caption: String,
    tip: Option<String>,
    body: AnyElement,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let id = SharedString::from(format!("tun-cfg-lbl-{caption}"));
    let label = div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .w(design::font_w_px(cx, LABEL_W))
        .flex_none()
        .whitespace_normal()
        .text_color(moon(p.text_muted))
        .child(caption)
        .when_some(tip, |el, tip| {
            el.tooltip(crate::panels::common::text_tooltip(tip))
        });
    h_flex()
        .w_full()
        .items_center()
        .gap(design::ui_px(cx, 6.0))
        .child(label)
        .child(body)
        .into_any_element()
}

#[cfg(test)]
mod tests;
