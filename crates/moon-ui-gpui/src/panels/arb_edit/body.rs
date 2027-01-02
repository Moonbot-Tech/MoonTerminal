//! The window's layout: what every row prints, and the roster itself.
//!
//! One line per venue, and the line IS the settings: order, visibility, name, colour. There is no
//! per-venue pane to open, because a venue has four settings and three of them are one click.

use gpui::*;
use moon_core::config::{ArbShow, ArbVenueCfg};
use moon_ui::{MoonButtonVariant, MoonCheckbox, MoonPalette, h_flex, v_flex};
use rust_i18n::t;

use super::ArbEditState;
use crate::chart_tabs::seg_row;
use crate::design::{self, moon};
use crate::panels::{micro_button, popup_group, toggle_variant};

/// Width of one micro glyph button.
const MICRO_W: f32 = 20.0;
/// Width of the venue name column.
const NAME_W: f32 = 110.0;

/// Venue columns the window is sized for.
///
/// The roster is every named exchange plus the deployer indices, and one column of them is a window
/// taller than most screens. TWO is what the dialog's width fits, so the lines-per-column follows
/// from the roster rather than the other way round: a fixed twelve once turned twenty-five venues
/// into three columns inside a two-column window, and every line overflowed.
const COLUMNS: usize = 2;

/// What the dialog stacks above and below the roster — title, print modes, footer, paddings — in
/// design pixels. The roster scrolls inside what the window has left: the dialog does not scroll by
/// itself, so without the cap the last venues sit below the window's edge, out of reach.
const AROUND_ROSTER: f32 = 360.0;
/// Least height the scrolling roster keeps in a very short window.
const ROSTER_MIN_H: f32 = 96.0;

/// Spread floors offered, in percent. `0` shows every venue and is the default.
///
/// Steps rather than a free field, like the caption editor's own thresholds: the window holds one
/// text input already — the venue name — and a second one for a number is a focus target nobody
/// asked for.
const MIN_ABS_STEPS: [f32; 6] = [0.0, 0.1, 0.25, 0.5, 1.0, 2.0];

/// Builds the dialog body: the print modes, the spread floor and the venue roster.
///
/// Args:
///     state: The open window's working roster.
///     viewport_h: Height of the window the dialog sits in, which caps the roster.
pub(super) fn dialog_body(
    state: &Entity<ArbEditState>,
    viewport_h: Pixels,
    cx: &mut App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let (cfg, dex_names) = {
        let s = state.read(cx);
        (s.cfg.clone(), s.dex_names.clone())
    };

    // What every row prints. One choice for the whole column: a roster where one venue showed a
    // price and the next a percentage would not be a column, it would be a list of unlike things.
    let show_row = {
        let state = state.clone();
        seg_row(
            "arb-show".to_string(),
            t!("arb.show").to_string(),
            ArbShow::ALL
                .iter()
                .map(|s| (t!(s.locale_key()).to_string(), *s == cfg.show))
                .collect(),
            96.0,
            p,
            cx,
            move |pick, cx| {
                if let Some(show) = ArbShow::ALL.get(pick).copied() {
                    ArbEditState::write(&state, cx, |cfg| cfg.show = show);
                }
            },
        )
    };

    let blocked_cb = {
        let state = state.clone();
        let on = cfg.mark_blocked;
        MoonCheckbox::new("arb-blocked")
            .label(t!("arb.mark_blocked").to_string())
            .checked(on)
            .on_change(move |v: &bool, _w, cx| {
                let v = *v;
                ArbEditState::write(&state, cx, |cfg| cfg.mark_blocked = v);
            })
    };

    // Which spreads are worth a LINE at all. A different question from the caption's colour
    // threshold — that one keeps the line and takes the paint off it — and the two are set in
    // different places for that reason.
    let min_row = {
        let state = state.clone();
        let current = MIN_ABS_STEPS
            .iter()
            .position(|v| (v - cfg.min_abs_pct).abs() < 0.001);
        seg_row(
            "arb-min".to_string(),
            t!("arb.min_abs").to_string(),
            MIN_ABS_STEPS
                .iter()
                .enumerate()
                .map(|(n, v)| {
                    let label = match *v == 0.0 {
                        true => t!("arb.min_abs_off").to_string(),
                        false => format!("{v}%"),
                    };
                    (label, Some(n) == current)
                })
                .collect(),
            48.0,
            p,
            cx,
            move |pick, cx| {
                if let Some(v) = MIN_ABS_STEPS.get(pick).copied() {
                    ArbEditState::write(&state, cx, |cfg| cfg.min_abs_pct = v);
                }
            },
        )
    };

    // The roster in COLUMNS. Filled column-first, so reading down a column follows the print order
    // the chart uses — a list that wrapped row-first would put the second venue beside the first
    // and read as a different order from the one it sets.
    let per_column = cfg.venues.len().div_ceil(COLUMNS).max(1);
    let mut list = h_flex().w_full().gap(design::ui_px(cx, 10.0));
    for column in 0..COLUMNS {
        let first = column * per_column;
        let last = ((column + 1) * per_column).min(cfg.venues.len());
        if first >= last {
            continue;
        }
        let mut lines = v_flex().flex_1().min_w_0().gap(design::ui_px(cx, 3.0));
        for ix in first..last {
            lines = lines.child(venue_line(state, &cfg.venues[ix], ix, &dex_names, p, cx));
        }
        list = list.child(lines);
    }

    // The dialog starts a tenth of the window down.
    let roster_h =
        (viewport_h * 0.9 - design::ui_px(cx, AROUND_ROSTER)).max(design::ui_px(cx, ROSTER_MIN_H));

    v_flex()
        .w_full()
        .gap(design::ui_px(cx, 8.0))
        .text_size(design::t_body(cx))
        .child(
            popup_group("arb-modes", t!("arb.printing").to_string())
                .child(show_row)
                .child(min_row)
                .child(blocked_cb),
        )
        .child(
            popup_group("arb-venues", t!("arb.venues").to_string()).child(
                div()
                    .id("arb-roster")
                    .w_full()
                    .max_h(roster_h)
                    .overflow_y_scroll()
                    .child(list),
            ),
        )
        .into_any_element()
}

/// One venue: order, visibility, name, colour.
fn venue_line(
    state: &Entity<ArbEditState>,
    venue: &ArbVenueCfg,
    ix: usize,
    dex_names: &[String],
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let micro_w = design::font_w(cx, MICRO_W);
    let up = {
        let state = state.clone();
        micro_button(
            format!("arb-up-{ix}"),
            "↑",
            t!("arb.move_up").to_string(),
            MoonButtonVariant::Ghost,
            false,
            micro_w,
            move |_w, cx| {
                ArbEditState::write(&state, cx, |cfg| {
                    if ix > 0 {
                        cfg.venues.swap(ix, ix - 1);
                    }
                });
            },
        )
    };
    let down = {
        let state = state.clone();
        micro_button(
            format!("arb-down-{ix}"),
            "↓",
            t!("arb.move_down").to_string(),
            MoonButtonVariant::Ghost,
            false,
            micro_w,
            move |_w, cx| {
                ArbEditState::write(&state, cx, |cfg| {
                    if ix + 1 < cfg.venues.len() {
                        cfg.venues.swap(ix, ix + 1);
                    }
                });
            },
        )
    };
    let eye = {
        let state = state.clone();
        let on = venue.visible;
        micro_button(
            format!("arb-eye-{ix}"),
            if on { "👁" } else { "–" },
            t!(if on { "arb.hide" } else { "arb.show_venue" }).to_string(),
            toggle_variant(on),
            on,
            micro_w,
            move |_w, cx| {
                ArbEditState::write(&state, cx, |cfg| {
                    if let Some(v) = cfg.venues.get_mut(ix) {
                        v.visible = !on;
                    }
                });
            },
        )
    };

    // Just the name. It is the PROTOCOL's — `ArbPlatformCode::name` for an exchange, the core's
    // own `known_dexes` entry for a deployer — and nothing here edits it: a renamed venue would
    // print a word no core ever sent, and the next person to read that chart would have no way to
    // tell which venue it is. A code the protocol cannot name shows its number, which is the honest
    // answer and is also what identifies it.
    let name = div()
        .w(px(design::font_w(cx, NAME_W)))
        .px(design::ui_px(cx, 4.0))
        .text_color(moon(match venue.color {
            Some(rgb) => gpui::rgb(rgb).into(),
            None => p.text,
        }))
        .child(venue.label_with(dex_names))
        .into_any_element();

    let venue_code = venue.code;
    let theme_state = state.clone();
    let default_color = p.text;
    let inherited = venue.color.is_none();
    let theme_color = micro_button(
        format!("arb-theme-{venue_code}"),
        "∅",
        t!("chart_labels.color_theme").to_string(),
        toggle_variant(inherited),
        inherited,
        micro_w,
        move |_, cx| {
            ArbEditState::write(&theme_state, cx, |cfg| {
                if let Some(v) = cfg.venues.iter_mut().find(|v| v.code == venue_code) {
                    v.color = if inherited { Some(default_color) } else { None };
                }
            });
        },
    );
    let color_state = state.clone();
    let color = crate::controls::color_picker::ColorPicker::new(
        format!("arb-color-{}-{venue_code}", state.entity_id()),
        design::hsla_to_rgb8(rgb(venue.color.unwrap_or(p.text)).into()),
        move |color, cx| {
            ArbEditState::write(&color_state, cx, |cfg| {
                if let Some(v) = cfg.venues.iter_mut().find(|v| v.code == venue_code) {
                    v.color = Some(design::rgb_to_u32(color));
                }
            });
        },
    );

    h_flex()
        .w_full()
        .items_center()
        .gap(design::ui_px(cx, 3.0))
        .child(up)
        .child(down)
        .child(eye)
        .child(name)
        .flex_wrap()
        .child(theme_color)
        .child(color)
        .into_any_element()
}
