//! Searchable block palette. Its miniatures describe the layout, never account values.

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::presets::ids::BlockKind as Kind;
use moon_ui::{MoonInput, MoonPalette, MoonSelectableCard, h_flex, v_flex};
use rust_i18n::t;

use super::super::{Screen, drag};
use crate::{design, persistence::panel_meta};

/// Registration order stays authoritative in both modes.
fn group(kind: Kind) -> usize {
    match kind {
        Kind::Chart | Kind::Books | Kind::BtcMini => 0,
        Kind::Orders | Kind::Assets | Kind::Figures => 1,
        Kind::Report | Kind::CoreStatus | Kind::Log => 2,
        Kind::Coins | Kind::Detects | Kind::DetectsStrip | Kind::News => 3,
        Kind::Buttons => 1,
        Kind::Tile | Kind::Button => 4,
    }
}

/// Exactly the same grid is used for built-in and custom cards.
pub(super) fn columns(width: f32, cx: &App) -> (usize, f32, f32) {
    let columns = if width >= design::ui_value(cx, 400.) {
        3
    } else {
        2
    };
    let gap = design::ui_value(cx, 8.);
    (
        columns,
        (width - gap * (columns - 1) as f32) / columns as f32,
        gap,
    )
}

/// A single result spans the row. At the minimum width two ordinary cards still fit.
pub(super) fn library(screen: &Entity<Screen>, width: f32, p: MoonPalette, cx: &App) -> Div {
    let state = screen.read(cx);
    let query = state.pane.search.read(cx).value().trim().to_lowercase();
    let disabled = state.editor.read(cx).saving;
    let mut list = v_flex().flex_none().child(
        div()
            .w_full()
            .mb(design::ui_px(cx, 12.))
            .debug_selector(|| "editor-search".into())
            .child(crate::problem_report::covers::covered_input(
                &state.pane.search,
                MoonInput::new("editor-find")
                    .state(&state.pane.search)
                    .size(design::INPUT_SIZE)
                    .disabled(disabled)
                    .cleanable(true)
                    .prefix(
                        svg()
                            .path("icons/search.svg")
                            .size(design::ui_px(cx, 14.))
                            .text_color(rgb(p.text_muted)),
                    )
                    .placeholder(t!("editor.search").to_string()),
            )),
    );
    let mut any = false;
    for (index, title) in [
        t!("editor.charts"),
        t!("editor.trading"),
        t!("editor.tables"),
        t!("editor.market"),
        t!("editor.own"),
    ]
    .into_iter()
    .enumerate()
    {
        if index == group(Kind::Button) {
            if let Some(own) = super::own_cards::section(screen, &title, &query, width, p, cx) {
                any = true;
                list = list.child(own);
            }
            continue;
        }
        let mut cards = Kind::ALL
            .iter()
            .copied()
            .filter(|&k| group(k) == index)
            .map(|k| {
                let name = if k == Kind::Chart {
                    SharedString::from(t!("hotkeys.group.chart").to_string())
                } else {
                    panel_meta::panel_title(k.panel_name())
                };
                (k, name)
            })
            .filter(|(k, name)| {
                name.to_lowercase().contains(&query)
                    || (*k == Kind::Chart
                        && panel_meta::panel_title(k.panel_name())
                            .to_lowercase()
                            .contains(&query))
            })
            .collect::<Vec<_>>();
        if cards.is_empty() {
            continue;
        }
        any = true;
        let (columns, card_width, gap) = columns(width, cx);
        let mut section = v_flex()
            .gap(design::ui_px(cx, 8.))
            .mb(design::ui_px(cx, 16.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_string()),
            );
        if columns == 2 && cards.len() % 2 == 1 {
            let (kind, label) = cards.remove(0);
            section = section.child(card(screen, kind, label, width, p, cx));
        }
        for row in cards.chunks(columns) {
            section =
                section.child(
                    h_flex().items_start().gap(px(gap)).children(row.iter().map(
                        |(kind, label)| card(screen, *kind, label.clone(), card_width, p, cx),
                    )),
                );
        }
        list = list.child(section);
    }
    if let Some(shelf) = super::spare::list(screen, &query, width, p, cx) {
        any = true;
        list = list.child(shelf);
    }
    list.when(!any, |d| {
        d.child(
            div()
                .text_color(rgb(p.text_muted))
                .child(t!("editor.not_found").to_string()),
        )
    })
}

/// The card owns its press, while the window continues to track the pointer beyond the pane.
fn card(
    screen: &Entity<Screen>,
    kind: Kind,
    label: SharedString,
    width: f32,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let name = kind.panel_name();
    let ui = screen.clone();
    let state = screen.read(cx);
    let disabled = state.editor.read(cx).saving;
    // At high zoom the scroll viewport can be shorter than a full miniature. Reserve
    // one caption line, its two insets, the divider and the card's two outer borders.
    // The pane has no measured height on the first frame. Start with the full card.
    let height = state.bounds.size.height.as_f32() / design::ui_value(cx, 1.);
    let page = if height > 0. {
        height - super::TAB_HEIGHT
    } else {
        f32::INFINITY
    };
    let caption = 16. + 2. * 6. + 3.;
    let art_height = (page - caption).clamp(0., 52.);
    #[cfg(test)]
    crate::shell::editor::tests::FIRST_ART.with(|first| {
        first.get_or_init(|| art_height);
    });
    let art = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| draw(kind, bounds, p, window),
    )
    .w_full()
    .h(design::ui_px(cx, art_height))
    .bg(rgb(p.chart_bg));
    // Extend the illustration to the inner edges of MoonSelectableCard's ten-pixel inset.
    let tooltip = crate::panels::common::text_tooltip(label.clone());
    let content = v_flex()
        .mx(-design::ui_px(cx, 10.))
        .my(-design::ui_px(cx, 10.))
        .when(art_height >= 16., |d| d.child(art))
        .child(
            div()
                .w_full()
                .when(page < 52. + caption + 16., |d| d.truncate())
                .border_t_1()
                .border_color(rgb(p.border_soft))
                .px(design::ui_px(cx, 8.))
                .py(design::ui_px(cx, 6.))
                .text_size(design::t_body_step_px(cx, -0.5))
                .line_height(design::ui_px(cx, 16.))
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        );
    div()
        .id(SharedString::from(format!("editor-card-{name}")))
        .w(px(width))
        .relative()
        .debug_selector(|| format!("editor-card-{name}"))
        .tooltip(tooltip)
        .rounded(design::ui_px(cx, 7.))
        .overflow_hidden()
        .child(
            MoonSelectableCard::new(format!("preset-card-{name}"))
                .disabled(disabled)
                .child(content),
        )
        .when(!disabled, |d| {
            d.cursor_grab()
                .on_mouse_down(MouseButton::Left, move |ev, w, cx| {
                    drag::card(&ui, kind, ev.position, w, cx);
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_1()
                        .rounded(design::ui_px(cx, 7.))
                        .border_color(transparent_black())
                        .hover(move |d| d.border_color(rgb(p.accent))),
                )
        })
        .into_any_element()
}

/// Keep the caption inside the visible corner of the full-size illustration.
pub(in crate::shell::editor) fn chart_picture(coin: String, p: MoonPalette, cx: &App) -> Div {
    let caption = coin.clone();
    v_flex()
        .flex_none()
        .w(px(400.))
        .h(px(230.))
        .bg(rgb(p.chart_bg))
        .debug_selector(|| "editor-chart-picture".into())
        .child(
            h_flex()
                .debug_selector(|| "editor-chart-caption".into())
                .w(px(240.))
                .h(px(28.))
                .flex_none()
                .px(px(10.))
                .items_center()
                .bg(rgb(p.shell_high))
                .child(
                    div()
                        .debug_selector(move || format!("editor-chart-coin-{caption}"))
                        .min_w_0()
                        .truncate()
                        .font_family(design::ui_font())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(design::t_body(cx))
                        .text_color(rgb(p.text))
                        .child(coin),
                ),
        )
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), w, _| draw(Kind::Chart, bounds, p, w),
            )
            .w_full()
            .flex_1(),
        )
}

/// Draw at a fixed aspect ratio like the other terminal mini charts.
fn draw(kind: Kind, rect: Bounds<Pixels>, p: MoonPalette, window: &mut Window) {
    let scale = (rect.size.width.as_f32() / 130.).min(rect.size.height.as_f32() / 52.);
    let origin = rect.center() - point(px(65. * scale), px(26. * scale));
    let pos = |x: f32, y: f32| origin + point(px(x * scale), px(y * scale));
    let tile =
        |x: f32, y: f32, w: f32, h: f32| Bounds::new(pos(x, y), size(px(w * scale), px(h * scale)));
    let line = |window: &mut Window, pts: &[(f32, f32)], color| {
        let mut path = PathBuilder::stroke(px(1.7 * scale));
        for (i, &(x, y)) in pts.iter().enumerate() {
            if i == 0 {
                path.move_to(pos(x, y));
            } else {
                path.line_to(pos(x, y));
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, rgb(color));
        }
    };
    let mut bar = |x, y, w, h, color, alpha| {
        window.paint_quad(fill(tile(x, y, w, h), design::moon_alpha(color, alpha)))
    };
    match kind {
        Kind::Chart => {
            for (i, top) in [20., 16., 12., 9., 5.].into_iter().enumerate() {
                let x = (i + 1) as f32 * 14.;
                let color = if i % 2 == 0 { p.green } else { p.red };
                bar(x, top, 1., 25., color, 1.);
                bar(x - 3., top + 5., 7., 14., color, 1.);
            }
            for (y, width) in [
                (4., 22.),
                (11., 16.),
                (18., 10.),
                (30., 10.),
                (37., 18.),
                (44., 24.),
            ] {
                bar(
                    122. - width,
                    y,
                    width,
                    5.,
                    if y < 26. { p.red } else { p.green },
                    0.38,
                );
            }
        }
        Kind::Books => {
            for (i, x) in [8., 50., 92.].into_iter().enumerate() {
                for (j, y) in [6., 14., 22., 31., 39.].into_iter().enumerate() {
                    bar(
                        x,
                        y,
                        14. + ((j * 7 + i * 5) % 20) as f32,
                        5.,
                        if y < 26. { p.red } else { p.green },
                        0.38,
                    );
                }
            }
        }
        Kind::BtcMini => line(
            window,
            &[
                (6., 38.),
                (18., 32.),
                (28., 36.),
                (42., 22.),
                (54., 27.),
                (68., 18.),
                (80., 24.),
                (94., 11.),
                (106., 15.),
                (122., 7.),
            ],
            p.text_soft,
        ),
        Kind::Figures => {
            line(window, &[(8., 40.), (70., 10.)], p.accent);
            line(
                window,
                &[(70., 38.), (118., 38.), (118., 22.), (70., 22.), (70., 38.)],
                p.accent,
            );
        }
        Kind::Detects => {
            for (i, y) in [5., 20., 35.].into_iter().enumerate() {
                bar(8., y, 114., 11., p.head_row, 1.);
                bar(8., y, 3., 11., if i == 0 { p.amber } else { p.accent }, 1.);
            }
        }
        Kind::DetectsStrip => {
            bar(0., 18., 130., 15., p.head_row, 1.);
            for (x, color) in [
                (5., p.amber),
                (35., p.accent),
                (65., p.green),
                (95., p.amber),
            ] {
                bar(x, 20., 3., 11., color, 1.);
                bar(x + 6., 24., 16., 2.4, p.text_muted, 1.);
            }
        }
        Kind::Log => {
            for (i, y) in [10., 19., 28., 37.].into_iter().enumerate() {
                bar(8., y, 14., 2., p.text_faint, 1.);
                bar(28., y, 60. + ((i * 23) % 34) as f32, 2., p.text_muted, 1.);
            }
        }
        Kind::News => {
            for y in [8., 24., 40.] {
                bar(8., y, 96., 2.4, p.text_soft, 1.);
                bar(8., y + 6., 40., 2., p.text_faint, 1.);
            }
        }
        Kind::Assets | Kind::CoreStatus => {
            for (i, y) in [10., 26., 42.].into_iter().enumerate() {
                let status = kind == Kind::CoreStatus;
                bar(
                    8.,
                    y - 4.,
                    8.,
                    8.,
                    if i == 1 {
                        p.amber
                    } else if status {
                        p.green
                    } else {
                        p.accent
                    },
                    1.,
                );
                bar(24., y - 1., 30., 2.4, p.text_muted, 1.);
                if status {
                    bar(66., y - 2., [34., 52., 22.][i], 5., p.accent, 0.5);
                } else {
                    bar(88., y - 1., 34., 2.4, p.text_muted, 1.);
                }
            }
        }
        Kind::Tile | Kind::Button => {}
        Kind::Report | Kind::Orders | Kind::Coins => {
            bar(0., 0., 130., 10., p.head_row, 1.);
            for (i, y) in [16., 26., 36.].into_iter().enumerate() {
                let color = if i == 1 { p.red } else { p.green };
                bar(8., y, 22., 2.4, p.text_faint, 1.);
                bar(40., y, 16., 2.4, p.text_faint, 1.);
                if kind == Kind::Report {
                    bar(64., y - 2., 24., 7., color, 0.55);
                } else {
                    bar(72., y, 20., 2.4, p.text_faint, 1.);
                }
                bar(104., y, 18., 2.4, color, 1.);
            }
            if kind == Kind::Report {
                bar(0., 43., 130., 9., p.head_row, 1.);
                bar(88., 46., 34., 3., p.green, 1.);
            }
        }
        Kind::Buttons => {
            for x in [8., 48., 88.] {
                window.paint_quad(
                    fill(tile(x, 17., 34., 18.), rgb(p.border_soft)).corner_radii(px(4. * scale)),
                );
                window.paint_quad(
                    fill(tile(x + 1., 18., 32., 16.), rgb(p.head_row)).corner_radii(px(3. * scale)),
                );
                window.paint_quad(
                    fill(tile(x + 9., 25., 16., 2.4), rgb(p.text_muted))
                        .corner_radii(px(1.2 * scale)),
                );
            }
        }
    }
}
