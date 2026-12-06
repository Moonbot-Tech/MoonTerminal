//! The current-price level's line in the chart-graphics popup's "Lines" frame: the level's own
//! checkbox and, on the same line at the right, the picker of where its price prints.
//!
//! One line across the whole popup, above the frame's two columns of switches: the picker belongs
//! to the level, and a dropdown squeezed into a half-width column wrapped its name letter by
//! letter. Every pick goes through [`super::write_cfg`] into the tab's
//! `ChartGraphicsCfg::price_level_label`, and travels with ⧉ like the switch beside it. The
//! picker stays readable but inert while the level itself is off: the home is a property of the
//! dash, and choosing one for a dash that is not drawn would change nothing on screen.

use gpui::*;
use moon_core::config::{ChartGraphicsCfg, PriceLevelLabel};
use moon_ui::{MoonButtonSize, MoonButtonVariant, MoonCheckbox, MoonDropdown, MoonPalette, h_flex};
use rust_i18n::t;

use super::{GraphicsPopupHost, write_cfg};
use crate::design;

/// Gap between the picker's name and its dropdown, before UI scaling.
const ROW_GAP: f32 = 4.0;

/// Trigger width before UI scaling: the longest home name of every shipped language whole, in
/// MoonUI's monospaced trigger face (0.6 × 14 px a cell at the default density, two cells for a
/// CJK character) plus the two-cell caret and 14 px of padding. The longest today is Spanish "En el
/// libro de órdenes": 22 cells → 216; the rest is headroom. `theme_contract` re-derives this from
/// the dictionaries, so a longer translation fails a test instead of showing an ellipsis.
const LEVEL_DD_W: f32 = 220.0;

/// The level's line: its checkbox on the left, the caption picker — its name, then the dropdown of
/// homes, disabled while the level is off — on the right.
///
/// Args:
///     id: Per-host element identity prefix.
///     entity: Popup host, written on every pick.
///     cfg: The target's graphics, read fresh on every render.
///     level_cb: The level's own checkbox, built beside the frame's other switches.
///     width: The frame's inner width, which the caller computes for a line spanning the popup.
///     p: Active palette.
///     cx: App context, for the type steps and the control tier.
pub(super) fn level_row<T: GraphicsPopupHost>(
    id: &str,
    entity: &Entity<T>,
    cfg: &ChartGraphicsCfg,
    level_cb: MoonCheckbox,
    width: Pixels,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let current = cfg.price_level_label;
    let enabled = cfg.price_level_line;
    let items = crate::panels::radio_items(
        PriceLevelLabel::ALL.iter().map(|spot| {
            (
                *spot,
                SharedString::from(format!("{id}-price-level-label-{spot:?}")),
                SharedString::from(t!(spot.locale_key()).to_string()),
            )
        }),
        current,
        crate::panels::RadioMark::Check,
        {
            let entity = entity.clone();
            move |app, spot: PriceLevelLabel| {
                write_cfg(&entity, app, |c| c.price_level_label = spot);
            }
        },
    );
    let dropdown = MoonDropdown::new(SharedString::from(format!("{id}-price-level-label")))
        .label(t!(current.locale_key()).to_string())
        .trigger_caret(true)
        .trigger_variant(MoonButtonVariant::Soft)
        .trigger_size(MoonButtonSize::density(cx))
        .trigger_width_scaled(LEVEL_DD_W)
        .fit_menu_width(LEVEL_DD_W, 260.0)
        .disabled(!enabled)
        .items(items);
    h_flex()
        .w(width)
        .items_center()
        .gap(design::ui_px(cx, ROW_GAP))
        // The checkbox takes what the picker leaves, so a long translation of its name shortens
        // the gap between the two rather than pushing the dropdown out of the frame.
        .child(div().flex_1().min_w_0().child(level_cb))
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_size(design::t_caption(cx))
                .text_color(rgb(if enabled { p.text } else { p.text_muted }))
                .child(t!("chart.graphics.price_level_label").to_string()),
        )
        .child(dropdown)
        .into_any_element()
}
