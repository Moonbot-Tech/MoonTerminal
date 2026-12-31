//! The appearance page stays in the common theme, including the inherited card captions.

use gpui::{prelude::FluentBuilder, *};
use moon_ui::{
    MoonSegmentDensity, MoonSegmentItem, MoonSegmentSelection, MoonSegmentedControl,
    MoonSelectableCard, MoonSlider, MoonTheme, h_flex, v_flex,
};
use rust_i18n::t;

use super::{
    Choice, MoonPalette, ScaleDrag, Screen, THEMES, UiThemeMode, card_palette, preview_percent,
    toggle,
};
use crate::{design, settings::theme_card_meta};

/// The track and its percentage share the last row of the page.
pub(super) const TRACK_HEIGHT: f32 = 22.;

/// Match the two section headers while keeping the body and inherited choices legible.
fn heading(label: String, cx: &App) -> Div {
    div()
        .mb(design::ui_px(cx, 8.))
        .text_size(design::t_body_step_px(cx, -1.5))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

/// Use the raised panel and readable chrome ink for the selected and resting choices.
fn selector_palette(p: MoonPalette) -> MoonPalette {
    MoonPalette {
        amber: p.panel_high,
        on_accent: p.text,
        accent_fg: p.text,
        border: p.chrome,
        ..design::chrome_label_palette(p)
    }
}

/// Give a long translated choice the room left by its shorter neighbour.
fn selector(
    screen: &Entity<Screen>,
    theme: bool,
    own: bool,
    width: f32,
    common: UiThemeMode,
    cx: &App,
) -> Stateful<Div> {
    let (id, labels) = if theme {
        (
            "editor-theme-source",
            [t!("editor.look.theme_common"), t!("editor.look.theme_own")],
        )
    } else {
        (
            "editor-scale-source",
            [t!("editor.look.scale_common"), t!("editor.look.scale_own")],
        )
    };
    let disabled = screen.read(cx).editor.read(cx).saving;
    let items = labels.map(|text| {
        MoonSegmentItem::new("", text.to_string())
            .density(MoonSegmentDensity::Compact)
            .fit_width(cx, 24., 4096.)
    });
    let p = MoonPalette::active(cx);
    // Two insets, the frame and the space between the two cells.
    let available = width - design::ui_value(cx, 8.);
    let spare = (available
        - items
            .iter()
            .map(MoonSegmentItem::resolved_width)
            .sum::<f32>())
        / 2.;
    let widths = items.each_ref().map(|item| item.resolved_width() + spare);
    let items = items.into_iter().enumerate().map(|(index, item)| {
        let w = widths[index];
        item.width(w)
            .selected((index == 1) == own)
            .disabled(disabled)
    });
    let target = screen.downgrade();
    let inset = design::ui_px(cx, 1.);
    let body = div()
        .w_full()
        .flex_none()
        .relative()
        .p(design::ui_px(cx, 2.))
        .rounded(design::ui_px(cx, 6.))
        .border(design::ui_px(cx, 1.))
        .border_color(rgb(p.border))
        .bg(rgb(p.chrome))
        .mb(design::ui_px(cx, 10.))
        .debug_selector(move || id.into())
        // MoonUI colours the selected border like its fill. Seat it on a one-pixel rim.
        .child(
            div()
                .absolute()
                .top(inset)
                .bottom(inset)
                .left(if own {
                    px(widths[0]) + inset * 3.
                } else {
                    inset
                })
                .w(px(widths[usize::from(own)]) + inset * 2.)
                .rounded(design::ui_px(cx, 5.))
                .bg(rgb(p.border)),
        )
        .child(
            MoonSegmentedControl::new(id)
                .density(MoonSegmentDensity::Compact)
                .selection(MoonSegmentSelection::Filled)
                .item_gap(2.)
                .items(items)
                .on_click(move |index, _, w, cx| {
                    w.blur();
                    let _ =
                        target.update(cx, |state, cx| toggle(state, theme, index == 1, common, cx));
                })
                .render_with_theme(selector_palette(p), MoonTheme::active_tokens(cx)),
        );
    screen
        .read(cx)
        .pane
        .look_target(Choice::Source { theme, common }, body, p)
}

/// The first mark previews the theme's accent even when the workspace inherits its theme.
fn title_marks(p: MoonPalette) -> [u32; 2] {
    [p.accent, p.text_faint]
}

/// A small title bar and eight candles preview the actual Settings palette for each mode.
fn miniature(mode: UiThemeMode, enabled: bool, cx: &App) -> Div {
    let p = card_palette(mode);
    let dot = |color| {
        div()
            .w(design::ui_px(cx, 14.))
            .h(design::ui_px(cx, 3.))
            .rounded(design::ui_px(cx, 2.))
            .bg(rgb(color))
    };
    v_flex()
        .h(design::ui_px(cx, 58.))
        .w_full()
        .flex_none()
        .bg(rgb(p.chart_bg))
        .when(!enabled, |d| d.opacity(0.75))
        .child(
            h_flex()
                .bg(rgb(p.shell_high))
                .w_full()
                .h(design::ui_px(cx, 9.))
                .pl(design::ui_px(cx, 5.))
                .gap(design::ui_px(cx, 3.))
                .items_center()
                .children(title_marks(p).map(dot)),
        )
        .child(
            h_flex()
                .w_full()
                .flex_1()
                .justify_center()
                .items_end()
                .pb(design::ui_px(cx, 8.))
                .gap(design::ui_px(cx, 3.))
                .children(
                    [9., 15., 12., 22., 18., 27., 24., 31.]
                        .into_iter()
                        .enumerate()
                        .map(|(i, h)| {
                            div()
                                .w(design::ui_px(cx, 6.))
                                .h(design::ui_px(cx, h))
                                .bg(rgb(if i % 3 == 2 { p.red } else { p.green }))
                        }),
                ),
        )
}

/// Keep names readable against the raised card even when their controls are inactive.
fn card_ink(p: MoonPalette, enabled: bool) -> u32 {
    if enabled {
        p.text
    } else {
        design::chrome_label_color(p)
    }
}

/// Keep the inherited miniature dimmed while leaving a direct choice available.
/// MoonSelectableCard's full disabled opacity would also halve the caption's contrast.
fn card(
    screen: &Entity<Screen>,
    mode: UiThemeMode,
    current: UiThemeMode,
    enabled: bool,
    p: MoonPalette,
    cx: &App,
) -> Stateful<Div> {
    let (id, label) = theme_card_meta(mode);
    let id = format!("editor-{id}");
    let caption = t!(label).to_string();
    let mut button = MoonSelectableCard::new(id.clone()).selected(current == mode);
    let choice = Choice::Theme(mode);
    if !screen.read(cx).editor.read(cx).saving {
        let target = screen.downgrade();
        button = button.on_click(move |_, w, cx| {
            w.blur();
            let _ = target.update(cx, |state, cx| choice.activate(state, cx));
        });
    }
    let body = v_flex()
        .m(-design::ui_px(cx, 10.))
        .overflow_hidden()
        .rounded(design::ui_px(cx, 6.))
        .child(miniature(mode, enabled, cx))
        .child(
            div()
                .px(design::ui_px(cx, 9.))
                .py(design::ui_px(cx, 6.))
                .text_size(design::t_body_step_px(cx, -1.))
                .line_height(design::ui_px(cx, 16.))
                .text_color(rgb(card_ink(p, enabled)))
                .font_weight(FontWeight::MEDIUM)
                .child(caption),
        );
    let control = div()
        .flex_1()
        .min_w_0()
        .debug_selector(move || id.clone())
        .child(button.child(body));
    screen.read(cx).pane.look_target(choice, control, p)
}

/// Capture the slider's real hit area. The pane delegates moves and release to the
/// window-level editor listener, so leaving the pane does not freeze the thumb.
fn capture_track(control: Div, screen: &Entity<Screen>) -> Div {
    let bounds = std::rc::Rc::new(std::cell::Cell::new(Bounds::default()));
    let measure = bounds.clone();
    let target = screen.downgrade();
    control
        .relative()
        .child(
            canvas(move |b, _, _| measure.set(b), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        )
        .capture_any_mouse_down(move |event, window, cx| {
            if event.button == MouseButton::Left {
                cx.stop_propagation();
                let _ = target.update(cx, |state, cx| {
                    ScaleDrag::start(state, bounds.get(), event.position, window, cx)
                });
            }
        })
}

/// Draw the familiar Settings controls without ever borrowing its live preview or write path.
pub(in crate::shell::editor::pane) fn view(
    screen: &Entity<Screen>,
    width: f32,
    p: MoonPalette,
    cx: &App,
) -> Div {
    let state = screen.read(cx);
    let editor = state.editor.read(cx);
    let value = editor.record.draft.look();
    let common = design::window_look::palette_mode(p);
    let enabled = value.theme().is_some() && !editor.saving;
    let zoom_enabled = !editor.saving;
    let percent = preview_percent(editor, value, cx);
    let gap = design::ui_px(cx, 8.);
    let cards = THEMES.chunks(2).map(|row| {
        h_flex()
            .w_full()
            .items_start()
            .gap(gap)
            .children(row.iter().map(|&mode| {
                card(
                    screen,
                    mode,
                    value.theme().unwrap_or(common),
                    enabled,
                    p,
                    cx,
                )
            }))
    });
    v_flex()
        .flex_none()
        .debug_selector(|| "editor-appearance".into())
        .child(heading(t!("iface.theme.title").to_string(), cx))
        .child(selector(
            screen,
            true,
            value.theme().is_some(),
            width,
            common,
            cx,
        ))
        .child(
            v_flex()
                .w_full()
                .gap(gap)
                .mb(design::ui_px(cx, 20.))
                .children(cards),
        )
        .child(heading(t!("iface.ui_zoom").to_string(), cx))
        .child(selector(
            screen,
            false,
            value.scale().is_some(),
            width,
            common,
            cx,
        ))
        .when(editor.scale.limited, |page| {
            page.child(
                div()
                    .w_full()
                    .flex_none()
                    .mb(design::ui_px(cx, 4.))
                    .text_color(rgb(design::chrome_label_color(p)))
                    .debug_selector(|| "editor-scale-limit".into())
                    .child(if editor.scale.limit.is_none() {
                        t!("editor.look.too_small", min = super::scale::MIN).to_string()
                    } else {
                        t!("editor.look.limit").to_string()
                    }),
            )
        })
        .child(
            h_flex()
                .w_full()
                .items_center()
                .h(design::ui_px(cx, TRACK_HEIGHT))
                .flex_none()
                .gap(gap)
                .child(
                    state.pane.look_target(
                        Choice::Scale,
                        div()
                            .flex_1()
                            .min_w_0()
                            .debug_selector(|| "editor-scale-slider".into())
                            .when(zoom_enabled, |d| capture_track(d, screen))
                            .child(
                                MoonSlider::new(&state.pane.look.slider)
                                    .id("editor-scale")
                                    .height(design::ui_value(cx, TRACK_HEIGHT))
                                    .disabled(value.scale().is_none() || !zoom_enabled),
                            ),
                        p,
                    ),
                )
                .child(
                    div()
                        .w(design::ui_px(cx, 44.))
                        .flex_none()
                        .text_align(TextAlign::Right)
                        .font_family(design::mono())
                        .font_weight(FontWeight::BOLD)
                        .debug_selector(|| "editor-scale-value".into())
                        .child(format!("{percent:.0}%")),
                ),
        )
}

#[cfg(test)]
mod tests;
