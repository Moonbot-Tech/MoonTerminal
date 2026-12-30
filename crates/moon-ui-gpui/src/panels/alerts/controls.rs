//! The Alerts panel's chrome: the filter toolbar at the top, the floating settings panel, and the
//! alert-playback bar at the bottom.

use super::*;
use moon_ui::{
    MoonButton, MoonButtonSize, MoonButtonVariant, MoonDropdown, MoonInput, MoonMenuItem, h_flex,
};
use rust_i18n::t;

use super::model::ALL_COLUMNS_MASK;
use crate::panels::common::SoundChoices;
use crate::panels::{RadioMark, radio_items};

/// Shared bottom-bar control height in pixels, keeping steppers, dropdowns and input aligned.
const CTRL_H: f32 = 26.0;

impl AlertsPanel {
    /// Build the filter row and reserve the menu's slot while the editor covers it.
    ///
    /// Laid out like the Report toolbar, in the order those panels read left to right — who
    /// (cores), what (scope), which instrument (coin) — so the two panels are not two different
    /// habits.
    pub(super) fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Spelled exactly as the Report toolbar is, down to the tailwind steps and the coin
        // field's raw 90: `design::ui_px` grows with the font slider and `px_2`/`gap_2` do not, so
        // writing this row "properly" made it drift wider than the panel beside it at any scale
        // above one. Two toolbars the user reads side by side have to be one habit, not two.
        h_flex()
            .flex_none()
            .w_full()
            .flex_wrap()
            .gap_2()
            .items_center()
            .px_2()
            .py_1()
            .child(crate::shell::editor::corner_control(
                self.core_combo(cx),
                cx,
            ))
            .child(crate::shell::editor::corner_control(
                self.scope_combo(cx),
                cx,
            ))
            // No caption beside the field; the placeholder carries the word. See the Report's row.
            .child(
                div()
                    .w(px(90.0))
                    .child(crate::problem_report::covers::covered_input(
                        &self.coin_input,
                        MoonInput::new("alerts-coin")
                            .state(&self.coin_input)
                            // The Report's own placeholder, not a second wording for the same field:
                            // the two coin filters sit one panel apart and are read as one control.
                            .placeholder(t!("report.filter.coin_ph").to_string())
                            .size(design::INPUT_SIZE)
                            // A filter with no ✕ can only be undone by holding backspace.
                            .cleanable(true),
                    )),
            )
            .child(div().flex_1())
            .child(crate::shell::editor::corner_control(
                self.columns_menu(cx),
                cx,
            ))
    }

    /// Build the shared core dropdown from the effective Classic or Auto scope.
    ///
    /// Classic mode presents the retained multi-selection. Auto mode renders a non-interactive
    /// pinned scope chip naming the workspace label instead of the dropdown, so callbacks cannot
    /// alter the retained Classic selection.
    ///
    /// Args:
    ///     cx: Panel context used to resolve workspace ownership and wire Classic callbacks.
    ///
    /// Returns:
    ///     Interactive Classic selector or non-interactive pinned scope chip.
    fn core_combo(&self, cx: &Context<Self>) -> AnyElement {
        let b = self.backend.read(cx);
        let scope = self.block.header_scope(b, self.effective_scope(b));
        let workspace_owned = scope.is_workspace_owned();
        let effective_selection: HashSet<CoreId> = scope.ids().iter().copied().collect();
        let (cores, venues) = {
            let b = self.backend.read(cx);
            (self.group_cores(b), b.session.core_venues())
        };
        let pinned_label = match scope.label() {
            crate::workspace::EffectiveScopeLabel::Overview => Some(self.block.overview_label(
                b,
                scope.ids(),
                |n| t!("alerts.cores_n", n = n).to_string(),
            )),
            crate::workspace::EffectiveScopeLabel::Core(core) => cores
                .iter()
                .find(|(id, _)| *id == core)
                .map(|(_, name)| name.clone()),
            crate::workspace::EffectiveScopeLabel::All
            | crate::workspace::EffectiveScopeLabel::Selection(_) => None,
        };
        let selection = if workspace_owned {
            &effective_selection
        } else {
            &self.sel_cores
        };
        if workspace_owned {
            let p = MoonPalette::active(cx);
            let label = pinned_label.unwrap_or_else(|| {
                crate::controls::core_selection_summary(
                    &cores,
                    selection,
                    crate::controls::CoreAllRowMode::ImplicitOrComplete,
                    t!("alerts.all_cores").as_ref(),
                    &|n| t!("alerts.cores_n", n = n).to_string(),
                )
                .label
            });
            let width = px(crate::controls::pinned_scope_width(
                cx,
                &label,
                crate::controls::CORE_COMBO_TRIGGER_W,
                crate::controls::PINNED_SCOPE_TRIGGER_MAX_W,
            ));
            #[cfg(test)]
            crate::panels::common::tests::record_scope_label(&label);
            let chip = crate::panels::pinned_scope_host(
                "alerts-cores-tip",
                "alerts-cores",
                label,
                width,
                p,
                cx,
            );
            crate::problem_report::covers::pinned_core(scope.label(), chip)
        } else {
            let view = cx.entity();
            let exchange_view = view.clone();
            let extras =
                crate::controls::core_combo_extras(!workspace_owned, &view, &self.backend, cx);
            crate::controls::core_combo(
                "alerts-cores",
                &cores,
                venues,
                selection,
                crate::controls::CoreAllRowMode::ImplicitOrComplete,
                t!("alerts.all_cores").to_string(),
                |n| t!("alerts.cores_n", n = n).to_string(),
                170.0,
                extras,
                cx,
                move |id, app| {
                    view.update(app, |this, cx| this.toggle_core(id, cx));
                },
                move |exchange_cores, app| {
                    exchange_view.update(app, |this, cx| {
                        this.toggle_exchange_cores(exchange_cores, cx)
                    });
                },
            )
            .into_any_element()
        }
    }

    /// Builds the scope field: where a figure came from, and whether it is armed — in ONE dropdown.
    ///
    /// Two independent filters, but they are always read as one question ("which figures am I
    /// looking at"), so they share a field split by a separator, the way the Report scope field
    /// groups its own. The trigger summarizes both in short words and says only "all" when neither
    /// narrows anything, rather than repeating the same word twice.
    fn scope_combo(&self, cx: &Context<Self>) -> impl IntoElement {
        let kind = self.view.kind;
        let arm = self.view.arm;
        // Each filter contributes a word only when it narrows something, so "neither narrows" is
        // simply the empty list — no second place where both-`All` is spelled out.
        let mut parts: Vec<String> = Vec::new();
        match kind {
            KindFilter::All => {}
            KindFilter::Moonbot => parts.push(t!("alerts.short.moonbot").to_string()),
            KindFilter::Terminal => parts.push(t!("alerts.short.terminal").to_string()),
        }
        match arm {
            ArmFilter::All => {}
            ArmFilter::Armed => parts.push(t!("alerts.short.armed").to_string()),
            ArmFilter::Unarmed => parts.push(t!("alerts.short.unarmed").to_string()),
        }
        let label = match parts.is_empty() {
            true => t!("report.filter.all").to_string(),
            false => parts.join("/"),
        };
        let kind_view = cx.entity();
        let arm_view = kind_view.clone();
        let mut items = radio_items(
            [
                (
                    KindFilter::All,
                    "al-kind-all".into(),
                    t!("alerts.filter.kind.all").to_string().into(),
                ),
                (
                    KindFilter::Moonbot,
                    "al-kind-mb".into(),
                    t!("alerts.filter.kind.moonbot").to_string().into(),
                ),
                (
                    KindFilter::Terminal,
                    "al-kind-term".into(),
                    t!("alerts.filter.kind.terminal").to_string().into(),
                ),
            ],
            kind,
            RadioMark::Check,
            move |app, v| Self::mutate(&kind_view, app, |s| s.kind = v),
        );
        items.push(MoonMenuItem::separator());
        items.extend(radio_items(
            [
                (
                    ArmFilter::All,
                    "al-arm-all".into(),
                    t!("alerts.filter.arm.all").to_string().into(),
                ),
                (
                    ArmFilter::Armed,
                    "al-arm-on".into(),
                    t!("alerts.filter.arm.on").to_string().into(),
                ),
                (
                    ArmFilter::Unarmed,
                    "al-arm-off".into(),
                    t!("alerts.filter.arm.off").to_string().into(),
                ),
            ],
            arm,
            RadioMark::Check,
            move |app, v| Self::mutate(&arm_view, app, |s| s.arm = v),
        ));
        MoonDropdown::new("alerts-scope")
            .label(label)
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            // Report's rule for the same kind of field: 102 is the floor, and it grows only for a
            // label that would otherwise be ellipsised.
            .fit_trigger_width(102.0, 170.0)
            .fit_menu_width(200.0, 560.0)
            .items(items)
    }

    /// Builds the persisted visible-column menu, matching the other tables' icon selector.
    ///
    /// `close_on_select(false)` keeps the menu open for several edits. The action column is not
    /// offered at all — it holds the only delete and settings buttons — and the last remaining
    /// hideable column cannot be switched off either.
    fn columns_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let cur = self.view;
        let mut menu = MoonDropdown::new("alerts-columns")
            // The shared column-selector asset; the choice and the childless trigger are
            // `design::COLUMN_SELECTOR_ICON`'s contract.
            .trigger_icon(design::COLUMN_SELECTOR_ICON)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .trigger_width(design::glyph_btn_w(cx))
            .fit_menu_width(180.0, 560.0)
            .close_on_select(false);
        let all_on = cur.columns == ALL_COLUMNS_MASK;
        let all_view = view.clone();
        menu = menu.item(
            MoonMenuItem::with_key("al-col-all", t!("report.filter.all").to_string())
                .checked(all_on)
                .selected(all_on)
                .on_click(move |_, _, app| {
                    Self::mutate(&all_view, app, |v| {
                        // Clicking All again strips the table back to its first column plus the
                        // actions, which is the smallest set the panel still works in.
                        v.columns = if v.columns == ALL_COLUMNS_MASK {
                            AlCol::ALL[0].bit() | AlCol::Actions.bit()
                        } else {
                            ALL_COLUMNS_MASK
                        };
                    })
                }),
        );
        for col in AlCol::ALL.into_iter().filter(|c| c.hideable()) {
            let shown = cur.shows(col);
            // The last hideable column stays: an actions-only table shows nothing to act on.
            let last_visible = shown && cur.columns == col.bit() | AlCol::Actions.bit();
            let view = view.clone();
            menu = menu.item(
                MoonMenuItem::with_key(format!("al-col-{}", col.key()), col.title())
                    .checked(shown)
                    .disabled(last_visible)
                    .on_click(move |_, _, app| {
                        Self::mutate(&view, app, |v| {
                            let next = v.columns ^ col.bit();
                            if next & !AlCol::Actions.bit() != 0 {
                                v.columns = next;
                            }
                        })
                    }),
            );
        }
        div()
            .id("alerts-cols-tip")
            .tooltip(crate::panels::common::text_tooltip(
                t!("alerts.columns").to_string(),
            ))
            .child(menu)
    }

    /// Builds the alert-playback bar: duration, repeat, sound, and the KeepAlert caption.
    pub(super) fn bottom_bar(&self, p: MoonPalette, cx: &mut Context<Self>) -> impl IntoElement {
        // Place each caption above a fixed-height control so all controls share a bottom baseline.
        // Every metric is resolved through `design` BEFORE the closures, both so the bar scales with
        // the Font setting and so a closure does not retain `cx` and conflict with the stepper's
        // `cx.listener` calls.
        let cap = design::t_caption(cx);
        let cap_h = design::ui_px(cx, 13.0);
        let ctrl_h = design::ui_px(cx, CTRL_H);
        let gap_s = design::ui_px(cx, 2.0);
        let gap_m = design::ui_px(cx, 3.0);
        let value_w = design::font_w_px(cx, 34.0);
        let duration_s = self.backend.read(cx).alert_duration_s();
        let repeat = self.backend.read(cx).alert_repeat();
        let field = move |title: String, control: AnyElement| {
            v_flex()
                .flex_none()
                .gap(gap_m)
                .child(
                    div()
                        .h(cap_h)
                        .font_family(design::ui_font())
                        .text_size(cap)
                        .text_color(moon(p.text_muted))
                        .child(title),
                )
                .child(h_flex().h(ctrl_h).items_center().child(control))
        };
        let stepper = |id: &'static str,
                       val: String,
                       dn: fn(&mut AlertsPanel, &mut Context<AlertsPanel>),
                       up: fn(&mut AlertsPanel, &mut Context<AlertsPanel>),
                       cx: &mut Context<Self>|
         -> AnyElement {
            h_flex()
                .h(ctrl_h)
                .items_center()
                .gap(gap_s)
                .child(
                    MoonButton::new((id, 0u64))
                        .label("‹")
                        .variant(MoonButtonVariant::Soft)
                        .on_click(cx.listener(move |this, _, _w, cx| {
                            dn(this, cx);
                            cx.notify();
                        }))
                        .render(),
                )
                .child(crate::panels::common::whole_rows::figure(
                    div()
                        .flex_none()
                        .w(value_w)
                        .text_center()
                        .text_color(moon(p.text))
                        .child(val),
                ))
                .child(
                    MoonButton::new((id, 1u64))
                        .label("›")
                        .variant(MoonButtonVariant::Soft)
                        .on_click(cx.listener(move |this, _, _w, cx| {
                            up(this, cx);
                            cx.notify();
                        }))
                        .render(),
                )
                .into_any_element()
        };
        // Facet skin: the bar paints no fill of its own and its top rule fades toward the edges.
        let facet = design::is_facet(cx);
        h_flex()
            .flex_none()
            .w_full()
            .overflow_hidden()
            .px(design::ui_px(cx, 10.0))
            .py(design::ui_px(cx, 8.0))
            .gap(design::ui_px(cx, 16.0))
            .when(!facet, |bar| bar.bg(moon(p.shell_high)))
            .border_t_1()
            .border_color(moon(p.border))
            .when(facet, |bar| {
                design::facet_top_rule(bar, design::facet_ink(p, design::FACET_PANEL_RULE))
            })
            .items_end()
            .child(field(
                t!("alerts.duration").to_string(),
                stepper(
                    "alert-dur",
                    format!("{duration_s}"),
                    |v, cx| v.step_duration(cx, false),
                    |v, cx| v.step_duration(cx, true),
                    cx,
                ),
            ))
            .child(field(
                t!("alerts.repeat").to_string(),
                stepper(
                    "alert-rep",
                    format!("{repeat}"),
                    |v, cx| v.step_repeat(cx, false),
                    |v, cx| v.step_repeat(cx, true),
                    cx,
                ),
            ))
            .child(field(
                t!("alerts.sound").to_string(),
                crate::problem_report::covers::covered_whole(self.sound_dropdown(cx)),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .truncate()
                    .font_family(design::ui_font())
                    .text_size(cap)
                    .text_color(moon(p.text_muted))
                    .child(t!("alerts.duration_hint").to_string()),
            )
            .child(crate::panels::common::whole_rows::figure(
                div().flex_none().text_color(moon(p.text_muted)).child(
                    self.block
                        .missing(
                            self.backend.read(cx),
                            &self.effective_scope(self.backend.read(cx)),
                        )
                        .unwrap_or_else(|| t!("alerts.count", n = self.rows.len()).to_string()),
                ),
            ))
    }

    /// Steps the persisted figure-alert card duration by five seconds.
    ///
    /// Args:
    ///     cx: Panel context used to read and write the layout-backed value.
    ///     up: `true` widens the lifetime, `false` shortens it.
    fn step_duration(&mut self, cx: &mut Context<Self>, up: bool) {
        let cur = self.backend.read(cx).alert_duration_s();
        let next = if up {
            cur.saturating_add(5)
                .min(moon_core::config::ALERT_DURATION_S_MAX)
        } else {
            cur.saturating_sub(5)
                .max(moon_core::config::ALERT_DURATION_S_MIN)
        };
        self.backend.update(cx, |b, _| b.set_alert_duration_s(next));
    }

    /// Steps the persisted figure-alert sound play count by one.
    ///
    /// Args:
    ///     cx: Panel context used to read and write the layout-backed value.
    ///     up: `true` plays more times, `false` plays fewer, down to silence at zero.
    fn step_repeat(&mut self, cx: &mut Context<Self>, up: bool) {
        let cur = self.backend.read(cx).alert_repeat();
        let next = if up {
            cur.saturating_add(1)
                .min(moon_core::config::ALERT_REPEAT_MAX)
        } else {
            cur.saturating_sub(1)
        };
        self.backend.update(cx, |b, _| b.set_alert_repeat(next));
    }

    /// Builds the default-sound dropdown for an alert without a strategy sound.
    ///
    /// Selecting an entry updates the persisted default and plays it immediately as a preview.
    fn sound_dropdown(&self, cx: &Context<Self>) -> impl IntoElement {
        let cur = self.backend.read(cx).alert_sound();
        let backend = self.backend.clone();
        // The selection is read from the backend at render time and is not part of the row
        // signature, so the panel is told directly rather than left to catch up on the gate's
        // next second — the label and the check mark would lag a visible beat behind the click.
        let view = cx.entity();
        let choices = SoundChoices::for_current(&cur);
        let label = choices
            .selected_label()
            .unwrap_or_else(|| SharedString::from(cur.clone()));
        let options = choices.rows("snd");
        let stems = std::rc::Rc::new(choices.stems);
        let items = radio_items(
            options,
            choices.selected.unwrap_or(usize::MAX),
            RadioMark::Check,
            move |app, row: usize| {
                let Some(name) = stems.get(row).cloned() else {
                    return;
                };
                backend.update(app, |b, bcx| {
                    b.set_alert_sound(name.clone());
                    bcx.notify();
                });
                view.update(app, |_, cx| cx.notify());
                crate::media::sound::play(&name);
            },
        );
        crate::panels::common::sound_dropdown("alerts-sound", label.to_string(), 120.0, cx)
            .trigger_variant(MoonButtonVariant::Soft)
            .fit_menu_width(150.0, 560.0)
            .items(items)
    }
}
