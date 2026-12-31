//! Detection-feed display configurator shared by the panel toolbar and relocated gears.
//! Its moonui overlay layer is not clipped by the panel. Outside-click dismissal is off to protect
//! the nested field menus; the close button or the gear dismisses it. The size
//! tab selects the ACTIVE feed size, so switching tabs updates the feed immediately as a live
//! preview. Width, height, rail, and gradient sliders, the chart type, and a slot grid mirror the
//! field positions on each card (mini 2×2, medium 3×2, large 3×3) inside a rail-backed card frame.
//! Controls follow the chart-settings popup idiom: framed groups, segments, and stateless controls.
//! Copy and Paste exchange one group's configuration as detects_view.toml text, like Settings tabs.

use gpui::prelude::FluentBuilder as _;
use gpui::*;
use moon_ui::{
    MoonAccent, MoonButton, MoonButtonSize, MoonButtonVariant, MoonCheckbox, MoonDropdown,
    MoonNotification, MoonPalette, MoonPopover, MoonPopoverPlacement, MoonSegmentItem,
    MoonSegmentedControl, MoonSlider, MoonWindowExt as _, h_flex, v_flex,
};
use rust_i18n::t;

use moon_core::config::{
    DETECT_SIZE_LARGE, DETECT_SIZE_MEDIUM, DETECT_SIZE_MINI, DetectChart, DetectField,
    DetectViewCfg, detect_slot_count,
};

use super::{DetectsPanel, cards};
use crate::design;
use crate::panels::{
    POPUP_GROUP_INSET, RadioMark, popup_close_button, popup_group, popup_title, radio_items,
};

/// Popup width floor in logical pixels; the slot grid widens it when its fields need more.
///
/// This is the CONTENT width handed to `MoonPopover::content_width_ui`; the popover adds its own
/// padding and border around it.
const POPUP_W: f32 = 560.0;
/// Floor of a slot's field trigger, in design units.
pub(super) const SLOT_FIELD_MIN_W: f32 = 76.0;
/// Micro toggles after a large slot's field, each 20 wide with a 2-pixel gap before it.
const SLOT_TOGGLES_W: f32 = 3.0 * (20.0 + 2.0);
/// Gap between two slot cells on a grid row.
const SLOT_GAP: f32 = 6.0;
/// Horizontal padding of the mock card around the grid (left 12, right 8).
const GRID_PAD_X: f32 = 20.0;
/// Margin that keeps the last toggle off the card's right border.
const GRID_SLACK: f32 = 8.0;

/// Size tabs as `(size code, localization key)` pairs.
const TABS: [(u8, &str); 3] = [
    (DETECT_SIZE_MINI, "detects.view.size_mini"),
    (DETECT_SIZE_MEDIUM, "detects.view.size_medium"),
    (DETECT_SIZE_LARGE, "detects.view.size_large"),
];

/// Chart types as `(value, localization key)` pairs.
const CHARTS: [(DetectChart, &str); 3] = [
    (DetectChart::None, "detects.cfg.chart_none"),
    (DetectChart::Candles, "detects.cfg.chart_candles"),
    (DetectChart::Line, "detects.cfg.chart_line"),
];

/// Design width every slot's field trigger draws at: the longest field name in the active
/// language, so no closed slot cuts its word and the grid columns stay straight.
fn slot_field_w(cx: &App) -> f32 {
    let labels: Vec<String> = DetectField::ALL
        .iter()
        .map(|f| t!(field_key(*f)).to_string())
        .collect();
    crate::controls::trigger_fit::widest_design(
        cx,
        labels.iter().map(String::as_str),
        MoonButtonSize::density(cx),
        SLOT_FIELD_MIN_W,
    )
}

/// Popup content width in `ui` design units, derived from the widest three-slot grid row.
///
/// The field triggers fit through the font channel and the rest of the row through `ui`, so the
/// trigger is converted by its own rendered width rather than added as a design number.
pub(super) fn popup_w(cx: &App) -> f32 {
    let ui_scale = (design::ui_value(cx, 100.0) / 100.0).max(f32::EPSILON);
    let size = MoonButtonSize::density(cx);
    let field = slot_field_w(cx) * crate::controls::trigger_fit::design_scale(cx, size) / ui_scale;
    let row = 3.0 * (field + SLOT_TOGGLES_W) + 2.0 * SLOT_GAP;
    POPUP_W.max((row + GRID_PAD_X + GRID_SLACK + POPUP_GROUP_INSET).ceil())
}

/// Returns the localization key for a slot-field label.
pub(super) fn field_key(f: DetectField) -> &'static str {
    match f {
        DetectField::None => "detects.field.none",
        DetectField::Coin => "detects.field.coin",
        DetectField::Time => "detects.view.time",
        DetectField::Badge => "detects.view.badge",
        DetectField::Core => "detects.view.core",
        DetectField::Vol24h => "detects.field.v24",
        DetectField::Vol1h => "detects.field.v1",
        DetectField::Delta24h => "detects.field.d24",
        DetectField::Delta1h => "detects.field.d1",
        DetectField::Exchange => "detects.view.exchange",
        DetectField::ExchangeKind => "detects.view.exchange_kind",
        DetectField::Strategy => "detects.field.strategy",
    }
}

impl DetectsPanel {
    /// Keep the thumbs aligned even when another window applies a preset.
    /// SliderState::set_value updates the thumb without emitting Change.
    pub(super) fn seed_sliders(
        &self,
        cfg: &DetectViewCfg,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let s = cfg.active();
        for (sl, v) in [
            (&self.w_slider, f32::from(s.w)),
            (&self.h_slider, f32::from(s.h)),
            (&self.rail_slider, f32::from(s.rail_w_clamped())),
            (&self.grad_slider, f32::from(s.rail_grad)),
        ] {
            if sl.read(cx).value().end() != v {
                sl.update(cx, |s, c| s.set_value(v, window, c));
            }
        }
    }

    /// Copies the group's configuration to the clipboard as detects_view.toml text.
    fn copy_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.view_cfg(cx).to_share_string() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        window.push_notification(
            MoonNotification::success(t!("settings.copied").to_string()),
            cx,
        );
    }

    /// Parses a group configuration from the clipboard, persists it, and reseeds the sliders.
    fn paste_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        let Some(cfg) = DetectViewCfg::parse_share(&text) else {
            window.push_notification(
                MoonNotification::error(t!("settings.paste_wrong").to_string()),
                cx,
            );
            return;
        };
        self.write_view(cx, |c| *c = cfg);
    }
}

/// Keep the disabled face aligned with its enabled neighbour.
fn closed_gear() -> AnyElement {
    crate::panels::popup_gear_trigger(
        "detects-view-gear",
        t!("detects.cfg.title").to_string(),
        false,
    )
    .into_any_element()
}

/// Preserve the ordinary gear's width when no single feed can answer. A separate hitbox
/// keeps its explanation available while intercepting presses on the disabled face.
pub(super) fn disabled_gear() -> AnyElement {
    h_flex()
        .relative()
        .flex_none()
        .opacity(0.5)
        .child(closed_gear())
        .child(
            div()
                .id("detects-disabled-gear")
                .debug_selector(|| "detects-disabled-gear".into())
                .absolute()
                .inset_0()
                .occlude()
                .tooltip(crate::panels::common::text_tooltip_with_detail(
                    t!("detects.cfg.title").to_string(),
                    t!("workspace.status.unavailable").to_string(),
                )),
        )
        .into_any_element()
}

/// An empty gear band is still a destination in the editor when this feed has a header.
pub(super) fn toolbar(
    this: &DetectsPanel,
    window: &Window,
    p: MoonPalette,
    cx: &mut Context<DetectsPanel>,
) -> Option<Div> {
    use crate::chrome::{
        controls::{self, ControlHost, Drawn},
        lite::{LiteControl, LiteView},
    };
    use moon_core::config::presets::sections::bars::{BarId, controls::DETECTS_GEAR};
    let backend = this.backend.read(cx);
    let lite = LiteView::resolve(backend, &this.group, window.window_handle(), cx);
    let row = lite.row(&BarId::Detects);
    let mut places: Vec<_> = row
        .iter()
        .filter(|item| item.key() == DETECTS_GEAR)
        .map(|item| item.place().as_str())
        .collect();
    if places.is_empty()
        && !lite.moved(LiteControl::DetectsGear)
        && (lite.flashing(LiteControl::DetectsGear) || lite.held(LiteControl::DetectsGear))
    {
        places.push(DETECTS_GEAR);
    }
    if (places.is_empty() && lite.editor.is_none()) || !this.block.dock_header(backend) {
        return None;
    }
    let mut band = crate::panels::panel_band(cx)
        .relative()
        .debug_selector(|| "detects-gear-band".into());
    let mut count = places.len();
    if count > 1 {
        let gap = f32::from(window.rem_size()) / 2.;
        let step = design::action_control_h_value(cx) + gap;
        let width = this.gear_width.clone();
        let limit = move |w: f32| ((w - gap) / step).max(0.) as usize;
        let slots = limit(width.get().unwrap_or_default());
        if slots < count {
            count = slots.saturating_sub(1);
        }
        let panel = cx.weak_entity();
        band = band.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, _, app| {
                    let measured = f32::from(bounds.size.width);
                    width.set(Some(measured));
                    if limit(measured) != slots {
                        app.defer(move |app| {
                            let _ = panel.update(app, |_, cx| cx.notify());
                        });
                    }
                },
            )
            .absolute()
            .size_full(),
        );
    }
    let mut overflow = Vec::new();
    let mut ids = Vec::new();
    let visitors = controls::RowControls::default();
    for (index, place) in places.into_iter().enumerate() {
        let host = ControlHost {
            window: window.window_handle(),
            group: &this.group,
            row: &BarId::Detects,
            host: &this.block.name,
            place,
            count: None,
            tab: None,
        };
        let face = visitors.draw(DETECTS_GEAR, host, &this.backend, None, p, cx)?;
        if index < count {
            let child = lite.mark(LiteControl::DetectsGear, face.mount(false)?, cx);
            band = band.child(lite.editor_button(place, child));
        } else {
            if lite.editor.is_some() {
                ids.push(moon_core::config::presets::sections::bars::PlaceId(
                    place.into(),
                ));
            }
            overflow.push(face);
        }
    }
    if !overflow.is_empty() {
        let key = this.block.element_id("detects-more");
        band = band.child(if let Some(editor) = &lite.editor {
            editor.more(
                &lite,
                key,
                ids,
                Drawn::more_trigger("row-more", p),
                window,
                cx,
            )
        } else {
            Drawn::overflow(key, overflow, window.viewport_size().height, cx)
        });
    }
    if let Some(editor) = &lite.editor {
        Some(
            div()
                .w_full()
                .flex_none()
                .child(editor.lane(BarId::Detects, band.into_any_element())),
        )
    } else {
        Some(band)
    }
}

/// Build the existing configurator only for the placement that opened it.
pub(super) fn placed(
    this: &DetectsPanel,
    state: Entity<bool>,
    p: MoonPalette,
    cx: &mut Context<DetectsPanel>,
) -> MoonPopover {
    let panel = cx.weak_entity();
    let open = *state.read(cx);
    let gear = crate::panels::popup_gear_trigger(
        this.block.element_id("detects-view-gear"),
        t!("detects.cfg.title").to_string(),
        open,
    );
    let body = open.then(|| content(this, &this.view_cfg(cx), state.clone(), p, cx));
    let mut popover = MoonPopover::new(this.block.element_id("detects-view-popover"))
        .placement(MoonPopoverPlacement::BottomStart)
        .content_width_ui(popup_w(cx))
        .close_on_content_click(false)
        // A `MoonDropdown` menu inside this popover paints in its OWN deferred layer, outside
        // this popover's box, and `on_mouse_down_out` is bounds-based and runs in the CAPTURE
        // phase — so the click that picks an item reads as "outside" and would shut the popover
        // before the pick landed. Until MoonUI suppresses that (see the Popover entry in
        // docs-internal/FORK_BUGS.md), outside-click dismissal has to be off here; the ✕ and the
        // gear are the dismissal paths.
        .overlay_closable(false)
        .open(open)
        .on_open_change(move |open, _, app| {
            if open {
                let Some(feed) = panel.upgrade() else { return };
                let previous = feed.update(app, |p, _| p.open_gear.replace(state.downgrade()));
                if let Some(other) = previous.and_then(|weak| weak.upgrade())
                    && other != state
                    && *other.read(app)
                {
                    other.update(app, |value, cx| {
                        *value = false;
                        cx.notify();
                    });
                }
            }
            state.update(app, |value, cx| {
                *value = open;
                cx.notify();
            });
        })
        .trigger(gear);
    if let Some(body) = body {
        popover = popover.content(body);
    }
    popover
}

/// Builds a slider row with a left caption and a right value label.
///
/// `id` names the slider: left to the slider's default, the four rows of this popup were one
/// element path apiece, indistinguishable from outside.
fn slider_row(
    id: &'static str,
    caption: String,
    slider: &Entity<moon_ui::MoonSliderState>,
    value_label: String,
    p: MoonPalette,
    cx: &App,
) -> Div {
    h_flex()
        .w_full()
        .items_center()
        .gap(design::ui_px(cx, 6.0))
        .child(
            div()
                .w(design::ui_px(cx, 64.0))
                .flex_none()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text))
                .child(caption),
        )
        .child(
            div()
                .flex_1()
                .child(MoonSlider::new(slider).id(id).height(16.0)),
        )
        .child(
            div()
                .w(design::ui_px(cx, 34.0))
                .flex_none()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .child(value_label),
        )
}

/// Builds a micro slot toggle with a glyph and tooltip, styled like the drawing-tool buttons.
#[allow(clippy::too_many_arguments)]
fn slot_toggle(
    id: SharedString,
    glyph: &'static str,
    tip: String,
    on: bool,
    entity: Entity<DetectsPanel>,
    tab: u8,
    slot_ix: usize,
    set: fn(&mut moon_core::config::DetectSlot, bool),
) -> impl IntoElement {
    MoonButton::new(id)
        .label(glyph)
        .width(20.0)
        .variant(if on {
            MoonButtonVariant::Blue
        } else {
            MoonButtonVariant::Ghost
        })
        .selected(on)
        .tooltip(tip)
        .on_click(move |_, _w, app| {
            let next = !on;
            entity.update(app, |this, cx| {
                this.write_view(cx, |cfg| {
                    set(&mut cfg.size_cfg_mut(tab).slots[slot_ix], next);
                });
            });
        })
        .render()
}

/// A slot's field trigger, at the one width the longest field name needs.
pub(super) fn slot_dropdown(id: SharedString, label: String, cx: &App) -> MoonDropdown {
    let w = slot_field_w(cx);
    MoonDropdown::new(id)
        .label(label)
        .trigger_caret(true)
        .trigger_variant(MoonButtonVariant::Soft)
        .trigger_size(MoonButtonSize::density(cx))
        .fit_trigger_width(w, w)
        .fit_menu_width(130.0, 560.0)
}

/// Builds a slot cell with a field dropdown and tightly adjacent toggles.
///
/// A `MoonDropdown` nested in `MoonPopover` is safe since fork fix `0f3ace9`, which keeps deferred
/// rounds in place.
fn slot_cell(
    cfg: &DetectViewCfg,
    tab: u8,
    slot_ix: usize,
    cx: &mut Context<DetectsPanel>,
) -> impl IntoElement {
    let scfg = cfg.size_cfg(tab);
    let slot = scfg.slots[slot_ix];
    let entity = cx.entity();

    let entity_pick = entity.clone();
    let items = radio_items(
        DetectField::ALL.iter().map(|f| {
            (
                *f,
                SharedString::from(format!("ds-{tab}-{slot_ix}-{f:?}")),
                SharedString::from(t!(field_key(*f)).to_string()),
            )
        }),
        slot.field,
        RadioMark::Check,
        move |app, f: DetectField| {
            entity_pick.update(app, |this, cx| {
                this.write_view(cx, |cfg| {
                    cfg.size_cfg_mut(tab).slots[slot_ix].field = f;
                });
            });
        },
    );
    let dropdown = slot_dropdown(
        SharedString::from(format!("det-slot-{tab}-{slot_ix}")),
        t!(field_key(slot.field)).to_string(),
        cx,
    )
    .items(items);

    // Keep buttons adjacent to the field with no spacers, packing the cell to the left.
    let mut row = h_flex()
        .items_center()
        .gap(px(2.0))
        .debug_selector(move || format!("det-slot-cell-{tab}-{slot_ix}"))
        .child(
            div()
                .flex_none()
                .debug_selector(move || format!("det-slot-trigger-{tab}-{slot_ix}"))
                .child(dropdown),
        );
    let chart_on = scfg.chart != DetectChart::None;
    if tab != DETECT_SIZE_MINI && chart_on {
        row = row.child(slot_toggle(
            SharedString::from(format!("det-over-{tab}-{slot_ix}")),
            "▧",
            if slot.over {
                t!("detects.cfg.over_on").to_string()
            } else {
                t!("detects.cfg.over_off").to_string()
            },
            slot.over,
            entity.clone(),
            tab,
            slot_ix,
            |s, v| s.over = v,
        ));
    }
    row = row.child(slot_toggle(
        SharedString::from(format!("det-align-{tab}-{slot_ix}")),
        if slot.right { "⇥" } else { "⇤" },
        if slot.right {
            t!("detects.cfg.align_right").to_string()
        } else {
            t!("detects.cfg.align_left").to_string()
        },
        slot.right,
        entity.clone(),
        tab,
        slot_ix,
        |s, v| s.right = v,
    ));
    if tab == DETECT_SIZE_LARGE {
        row = row.child(slot_toggle(
            SharedString::from(format!("det-vpos-{tab}-{slot_ix}")),
            if slot.below { "↓" } else { "↑" },
            if slot.below {
                t!("detects.cfg.vpos_below").to_string()
            } else {
                t!("detects.cfg.vpos_above").to_string()
            },
            slot.below,
            entity.clone(),
            tab,
            slot_ix,
            |s, v| s.below = v,
        ));
    }
    row
}

/// Close the originating placement without changing another gear that edits the same feed.
fn content(
    this: &DetectsPanel,
    cfg: &DetectViewCfg,
    state: Entity<bool>,
    p: MoonPalette,
    cx: &mut Context<DetectsPanel>,
) -> AnyElement {
    let tab = cfg.size_clamped();
    let scfg = cfg.size_cfg(tab);
    let entity = cx.entity();

    // Header: title plus Copy and Paste actions.
    let head = h_flex()
        .w_full()
        .items_center()
        .child(popup_title(t!("detects.cfg.title"), p, cx))
        .child(
            MoonButton::new("det-view-copy")
                .label(t!("settings.copy").to_string())
                .variant(MoonButtonVariant::Ghost)
                .on_click(cx.listener(|this, _, window, cx| this.copy_view(window, cx)))
                .render(),
        )
        .child(
            MoonButton::new("det-view-paste")
                .label(t!("settings.paste").to_string())
                .variant(MoonButtonVariant::Ghost)
                .on_click(cx.listener(|this, _, window, cx| this.paste_view(window, cx)))
                .render(),
        )
        .child(popup_close_button("det-view-close", move |_, _, app| {
            state.update(app, |open, cx| {
                *open = false;
                cx.notify();
            })
        }));

    // Size tabs select the active feed size, making the feed itself the live preview.
    let entity_tab = entity.clone();
    let tabs = MoonSegmentedControl::new("det-view-tabs")
        .accent(MoonAccent::Blue)
        .items(TABS.iter().map(|(sz, key)| {
            let mut it = MoonSegmentItem::new("", t!(*key).to_string()).width(92.0);
            if *sz == tab {
                it = it.selected(true);
            }
            it
        }))
        .on_click(move |ix, _, _, app| {
            if let Some((sz, _)) = TABS.get(ix) {
                let sz = *sz;
                entity_tab.update(app, |this, cx| {
                    this.write_view(cx, |c| c.size = sz);
                });
            }
        })
        .render();
    // Delta precision (zero, one, or two decimals) is one setting shared by every size.
    let entity_dec = entity.clone();
    let cur_dec = cfg.delta_decimals_clamped();
    let dec_seg = MoonSegmentedControl::new("det-view-decimals")
        .accent(MoonAccent::Blue)
        .items((0..=2usize).map(|d| {
            let mut it = MoonSegmentItem::new("", format!("{d}")).width(26.0);
            if d == cur_dec {
                it = it.selected(true);
            }
            it
        }))
        .on_click(move |ix, _, _w, app| {
            entity_dec.update(app, |this, cx| {
                this.write_view(cx, |c| c.delta_decimals = ix as u8);
            });
        })
        .render();
    let tabs_row = h_flex()
        .w_full()
        .items_center()
        .child(tabs)
        .child(div().flex_1())
        .child(
            div()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .mr(design::ui_px(cx, 5.0))
                .child(t!("detects.cfg.decimals").to_string()),
        )
        .child(dec_seg);

    // Whether chart-routed detects join the feed. Like the decimals above it, this is one setting
    // for every size: it selects which rows the feed accepts, not how a card looks.
    let entity_atc = entity.clone();
    // The row is what keeps the checkbox at its own width: a checkbox placed straight into the
    // popup's column would be stretched across all 560 px, and every pixel of that is a click.
    let atc_row = h_flex()
        .w_full()
        .debug_selector(|| "detects-routed-setting".into())
        .child(
            MoonCheckbox::new("det-view-add-to-chart")
                .label(t!("detects.cfg.show_add_to_chart").to_string())
                .checked(cfg.show_add_to_chart)
                .on_change(move |checked: &bool, _w, app| {
                    let checked = *checked;
                    entity_atc.update(app, |this, cx| {
                        this.write_view(cx, |c| c.show_add_to_chart = checked);
                    });
                }),
        );

    // Card dimensions and chart type.
    let w_row = slider_row(
        "detects-frame-w",
        t!("detects.cfg.width").to_string(),
        &this.w_slider,
        format!("{}", scfg.w),
        p,
        cx,
    );
    let h_row = slider_row(
        "detects-frame-h",
        t!("detects.cfg.height").to_string(),
        &this.h_slider,
        format!("{}", scfg.h),
        p,
        cx,
    );
    let entity_chart = entity.clone();
    let chart_seg = MoonSegmentedControl::new("det-view-chart")
        .accent(MoonAccent::Blue)
        .items(CHARTS.iter().map(|(k, key)| {
            let mut it = MoonSegmentItem::new("", t!(*key).to_string()).width(70.0);
            if *k == scfg.chart {
                it = it.selected(true);
            }
            it
        }))
        .on_click(move |ix, _, _w, app| {
            if let Some((k, _)) = CHARTS.get(ix) {
                let k = *k;
                entity_chart.update(app, |this, cx| {
                    this.write_view(cx, |c| c.size_cfg_mut(c.size_clamped()).chart = k);
                });
            }
        })
        .render();
    let chart_row = h_flex()
        .w_full()
        .items_center()
        .gap(design::ui_px(cx, 6.0))
        .child(
            div()
                .w(design::ui_px(cx, 64.0))
                .flex_none()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text))
                .child(t!("detects.cfg.chart").to_string()),
        )
        .child(chart_seg);

    // Server rail: swatch caption plus width and gradient sliders.
    let rail_caption = h_flex()
        .items_center()
        .gap(design::ui_px(cx, 5.0))
        .child(
            div()
                .w(px(3.0))
                .h(px(12.0))
                .rounded(px(2.0))
                .bg(rgb(p.blue)),
        )
        .child(
            div()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .child(t!("detects.cfg.rail_hint").to_string()),
        );
    let rail_row = slider_row(
        "detects-rail-w",
        t!("detects.cfg.rail_w").to_string(),
        &this.rail_slider,
        format!("{}", scfg.rail_w_clamped()),
        p,
        cx,
    );
    let grad_row = slider_row(
        "detects-rail-grad",
        t!("detects.cfg.rail_grad").to_string(),
        &this.grad_slider,
        format!("{}", scfg.rail_grad_clamped()),
        p,
        cx,
    );

    // Slot grid mirrors card positions (mini 2×2, medium 3×2, large 3×3) inside a rail-backed
    // card frame, making the controls resemble the detection card they configure.
    let cols = if tab == DETECT_SIZE_MINI { 2 } else { 3 };
    let n = detect_slot_count(tab);
    let mut grid = v_flex().w_full().gap(design::ui_px(cx, 8.0));
    let mut ix = 0usize;
    while ix < n {
        let mut row = h_flex().w_full().gap(design::ui_px(cx, SLOT_GAP));
        for col in 0..cols {
            let i = ix + col;
            let cell = div().flex_1().min_w(px(0.0));
            row = row.child(if i < n {
                cell.child(slot_cell(cfg, tab, i, cx))
            } else {
                cell
            });
        }
        grid = grid.child(row);
        ix += cols;
    }
    // `panel_high` lifts the mock card off the popup body. It used to be `shell_high` against a
    // `panel_high` content fill; that fill is gone now that `MoonPopover` owns the surface, and
    // `MoonPopover` paints `shell_high` itself — keeping the old token would have flattened the
    // card into its own background and left it as a bare 1px outline.
    let grid_card = div()
        .debug_selector(|| "det-grid-card".into())
        .relative()
        .w_full()
        .rounded(design::ui_px(cx, 6.0))
        .border_1()
        .border_color(rgb(p.border))
        .bg(rgb(p.panel_high))
        // Facet skin: the surface the detect cards themselves take, so the mock stays a
        // picture of what it configures.
        .when(design::is_facet(cx), |card| {
            design::facet_surface(card, moon_ui::MoonFacetKind::Card, cx)
        })
        .overflow_hidden()
        // The rail overlay is drawn at an explicit width, so it has to be told how much of the
        // content box the group frame around it consumes.
        .children(cards::rail_layers(
            p.blue,
            3.0,
            20.0,
            popup_w(cx) - POPUP_GROUP_INSET,
            cx,
        ))
        .child(
            div()
                .w_full()
                .pl(px(12.0))
                .pr(design::ui_px(cx, 8.0))
                .py(design::ui_px(cx, 8.0))
                .child(grid),
        );

    // Chrome is MoonPopover's; see `popover_contents_do_not_paint_a_second_surface`.
    v_flex()
        .id(this.block.element_id("detects-view-popup"))
        .w_full()
        .gap(design::ui_px(cx, 8.0))
        .child(head)
        .child(tabs_row)
        .child(atc_row)
        .child(
            popup_group(
                "detects-frame-size",
                t!("detects.cfg.frame_size").to_string(),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(design::ui_px(cx, 6.0))
                    .child(w_row)
                    .child(h_row)
                    .child(chart_row),
            ),
        )
        .child(
            popup_group(
                "detects-frame-rail",
                t!("detects.cfg.rail_frame").to_string(),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap(design::ui_px(cx, 6.0))
                    .child(rail_caption)
                    .child(rail_row)
                    .child(grad_row),
            ),
        )
        .child(
            popup_group(
                "detects-frame-fields",
                t!("detects.cfg.frame_fields").to_string(),
            )
            .child(grid_card),
        )
        .into_any_element()
}
