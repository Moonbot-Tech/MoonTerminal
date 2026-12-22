//! Shared chooser for the Screener and the chart core's Coins table.

use super::table::ColDef;
use crate::design;
use gpui::*;
use moon_ui::{MoonButtonVariant, MoonDropdown, MoonMenuItem};
use rust_i18n::t;
use std::collections::HashSet;

/// The host applies a choice against its current state because the popup stays open.
#[derive(Clone, Copy)]
pub(crate) enum ColumnChoice {
    Default,
    All,
    Toggle(&'static str),
}

/// Build the same chooser for both tables, including any host-specific options above the columns.
/// Over `max_height`, given by a host whose window may be lower than the list, the list scrolls.
pub(crate) fn columns_menu(
    id: &'static str,
    columns: impl Iterator<Item = &'static ColDef> + Clone,
    visible: &HashSet<String>,
    extras: impl IntoIterator<Item = MoonMenuItem>,
    choose: impl Fn(ColumnChoice, &mut Window, &mut App) + Clone + 'static,
    max_height: Option<Pixels>,
    cx: &App,
) -> Stateful<Div> {
    let reset = choose.clone();
    let all = choose.clone();
    let all_on = columns.clone().all(|c| visible.contains(c.0));
    let mut menu = MoonDropdown::new(id)
        .trigger_icon(design::COLUMN_SELECTOR_ICON)
        .trigger_variant(MoonButtonVariant::Soft)
        .trigger_width(design::glyph_btn_w(cx))
        .fit_menu_width(170.0, 560.0)
        .close_on_select(false)
        .item(
            MoonMenuItem::with_key("col-default", t!("screener.default_view").to_string())
                .on_click(move |_, window, app| reset(ColumnChoice::Default, window, app)),
        )
        .items(extras)
        .item(MoonMenuItem::separator())
        .item(
            MoonMenuItem::with_key("col-all", t!("report.filter.all").to_string())
                .checked(all_on)
                .selected(all_on)
                .on_click(move |_, window, app| all(ColumnChoice::All, window, app)),
        );
    for &(key, title, ..) in columns {
        let shown = visible.contains(key);
        let toggle = choose.clone();
        menu = menu.item(
            MoonMenuItem::with_key(format!("col-{key}"), title)
                .checked(shown)
                .disabled(shown && visible.len() == 1)
                .on_click(move |_, window, app| toggle(ColumnChoice::Toggle(key), window, app)),
        );
    }
    if let Some(max_height) = max_height {
        menu = menu.menu_max_height(f32::from(max_height));
    }
    div()
        .id("screener-cols-tip")
        .tooltip(|_, cx| {
            cx.new(|_| moon_ui::MoonTooltipView::new(t!("screener.columns").to_string()))
                .into()
        })
        .child(menu)
}
