//! Active Order editor, ported from the Moonbot dialog. It opens from the side/type cell in the
//! Orders table or the chart order-line context menu. Market, side, status, size, strategy, and the
//! pending entry condition are read-only because the protocol does not edit them here. The active
//! leg price is submitted through `move_order`; changed SL, TS, TP, and VStop groups are submitted
//! through `update_order_stops` and `moon-core::feed::order_edit`. Cancel, the close button, and
//! overlay dismissal discard the dialog state without submitting it.

use gpui::prelude::FluentBuilder as _;
use gpui::*;
use moon_core::feed::{OrderRow, OrderStopsForm, StopGroupEdit, TakeProfitEdit, VStopEdit};
use moon_core::session::CoreId;
use moon_core::util::fmt::{DecimalPolicy, fixed_trimmed, parse_decimal};
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonCheckbox, MoonDialog, MoonInput, MoonInputState,
    MoonNotification, MoonPalette, MoonTone, MoonWindowExt as _, h_flex, v_flex,
};
use rust_i18n::t;

use crate::Backend;
use crate::design::{self, moon};

mod body;
mod submit;

#[cfg(test)]
mod tests;

use body::{dialog_body, dialog_footer};
use submit::apply;

/// Initial form values used to omit unchanged fields when OK builds its edit commands.
#[derive(Clone, Copy)]
struct InitVals {
    price: f64,
    sl_on: bool,
    sl_fixed: bool,
    sl_price: f64,
    ts_on: bool,
    ts_pct: Option<f64>,
    tp_on: bool,
    tp_price: f64,
    vstop_on: bool,
    vstop_fixed: bool,
    vstop_level: f64,
    vstop_vol: f64,
}

/// Toggle and input state captured by the open dialog. Closing or replacing the unique dialog drops
/// its captured entity after the dialog closures are released.
pub struct OrderEditState {
    /// Released with the dialog on every dismissal path.
    _preset_guard: std::rc::Rc<()>,
    backend: Entity<Backend>,
    /// Originating group whose Auto workspace may continue to authorize this editor. `None` marks
    /// global/chart authority that must preserve its existing behavior.
    authority_group: Option<String>,
    core: CoreId,
    uid: u64,
    row: OrderRow,
    core_name: String,
    /// Whether the worker status says entry execution completed. Executed orders seed the editable
    /// price from `row.sell_price`; pending orders seed it from `row.buy_price`.
    executed: bool,
    sl_on: bool,
    sl_fixed: bool,
    ts_on: bool,
    ts_fixed: bool,
    tp_on: bool,
    vstop_on: bool,
    vstop_fixed: bool,
    init: InitVals,
    price_input: Entity<MoonInputState>,
    sl_input: Entity<MoonInputState>,
    ts_input: Entity<MoonInputState>,
    tp_input: Entity<MoonInputState>,
    vstop_input: Entity<MoonInputState>,
    vstop_vol_input: Entity<MoonInputState>,
}

/// Formats a price with up to eight fixed decimal places and removes trailing zeroes, avoiding
/// scientific notation. Zero and non-finite values produce an empty string.
fn fmt_edit(v: f64) -> String {
    if !v.is_finite() || v == 0.0 {
        return String::new();
    }
    fixed_trimmed(v, 8)
}

/// Parses an input as `f64` after accepting commas as decimal points. Invalid syntax returns `None`;
/// callers apply any required positivity and finiteness checks.
fn parse_num(s: &str) -> Option<f64> {
    parse_decimal(s, DecimalPolicy::Any)
}

/// Compares numeric edits with a relative epsilon suitable for both large and micro prices.
fn differs(a: f64, b: f64) -> bool {
    (a - b).abs() > a.abs().max(b.abs()) * 1e-9 + 1e-12
}

/// Returns the same long/short and entry/exit side label and tone used by the Orders table.
fn side_label(r: &OrderRow, executed: bool) -> (&'static str, MoonTone) {
    match (r.is_short, executed) {
        (false, false) => ("BUY", MoonTone::Negative),
        (false, true) => ("SELL", MoonTone::Info),
        (true, false) => ("Short-S", MoonTone::Negative),
        (true, true) => ("Short-B", MoonTone::Info),
    }
}

/// Apply the modal frame shared by active-order and spot-order dialogs.
/// The caller supplies its width and localized title; palette and dismissal rules stay identical.
///
/// The flat frame — `shell_high` fill, `border` edge, solid rule under the title — is the Flat
/// skin's. Under Facet the dialog keeps the popup surface MoonUI gives it, and that rule fades.
///
/// Args:
///     dialog: Dialog under construction.
///     width: Fixed width in logical pixels.
///     title: Localized header text.
///     cx: Context supplying the active palette and container radius.
///
/// Returns:
///     The dialog with its shared frame, header, and cancel policy applied.
pub(crate) fn order_dialog_chrome(
    dialog: MoonDialog,
    width: f32,
    title: String,
    cx: &App,
) -> MoonDialog {
    let p = MoonPalette::active(cx);
    dialog
        .w(px(width))
        .close_button(true)
        .overlay(true)
        .overlay_closable(true)
        // Facet skin: no override, so MoonUI's popup surface shows.
        .when(!design::is_facet(cx), |dialog| {
            dialog.bg(moon(p.shell_high)).border_color(moon(p.border))
        })
        .rounded(design::r_container(cx))
        .text_color(moon(p.text))
        .header(
            div()
                .w_full()
                .py_2()
                .border_b_1()
                .border_color(moon(p.border))
                // Facet skin: the rule under the title fades toward the dialog's edges.
                .when(design::is_facet(cx), |header| {
                    design::facet_bottom_rule(
                        header,
                        design::facet_ink(p, design::FACET_PANEL_RULE),
                    )
                })
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .on_cancel(|_, _, _| true)
}

/// Open the unique order editor for one live order in the current window.
///
/// The initial draft is copied from the current store snapshot; a missing or already closed order
/// logs a warning and opens no dialog. Group-owned callers retain their group for dispatch-time
/// Auto-scope validation, while global/chart callers pass no group and preserve prior authority.
///
/// Args:
///     backend: Shared command and workspace authority.
///     authority_group: Originating group, or `None` for a global/chart surface.
///     core: Core containing the order at dialog-open time.
///     uid: Stable order identity on `core`.
///     window: Window that owns the unique dialog.
///     cx: Application context used to snapshot the row and construct inputs.
///
/// Returns:
///     Nothing; invalid order identity is logged and refused before dialog construction.
pub(crate) fn open_order_edit(
    backend: Entity<Backend>,
    authority_group: Option<String>,
    core: CoreId,
    uid: u64,
    window: &mut Window,
    cx: &mut App,
) {
    let (row, core_name) = {
        let b = backend.read(cx);
        let store = b.session.store();
        let Some(row) = store
            .core(core)
            .and_then(|d| d.orders.iter().find(|o| o.uid == uid).cloned())
        else {
            log::warn!(
                "order edit: order core={} uid={uid} not found",
                moon_core::feed::core_label(core)
            );
            return;
        };
        let core_name = b
            .session
            .sessions()
            .iter()
            .find(|s| s.id == core)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        (row, core_name)
    };
    let executed = super::orders::executed(&row);

    let init = InitVals {
        price: if executed {
            row.sell_price
        } else {
            row.buy_price
        },
        sl_on: row.sl_on,
        sl_fixed: row.sl_fixed,
        sl_price: row.stop_loss.unwrap_or(0.0),
        ts_on: row.ts_on,
        ts_pct: row.trailing_edit_pct(core),
        tp_on: row.take_profit.is_some(),
        tp_price: row.take_profit.unwrap_or(0.0),
        vstop_on: row.vstop_on,
        vstop_fixed: row.vstop_fixed,
        vstop_level: row.vstop_level,
        vstop_vol: row.vstop_vol,
    };
    let input = |window: &mut Window, cx: &mut App, v: f64| {
        cx.new(|cx| MoonInputState::new(window, cx).default_value(fmt_edit(v)))
    };
    let price_input = input(window, cx, init.price);
    let sl_input = input(window, cx, init.sl_price);
    let ts_input = cx.new(|cx| {
        MoonInputState::new(window, cx)
            .default_value(init.ts_pct.map(|pct| pct.to_string()).unwrap_or_default())
    });
    let tp_input = input(window, cx, init.tp_price);
    let vstop_input = input(window, cx, init.vstop_level);
    let vstop_vol_input = input(window, cx, init.vstop_vol);

    let guard = backend.update(cx, |b, _| b.preset_guards.hold(authority_group.clone()));
    let state = cx.new(|_| OrderEditState {
        _preset_guard: guard,
        backend,
        authority_group,
        core,
        uid,
        row,
        core_name,
        executed,
        sl_on: init.sl_on,
        sl_fixed: init.sl_fixed,
        ts_on: init.ts_on,
        ts_fixed: init.ts_pct.is_some(),
        tp_on: init.tp_on,
        vstop_on: init.vstop_on,
        vstop_fixed: init.vstop_fixed,
        init,
        price_input,
        sl_input,
        ts_input,
        tp_input,
        vstop_input,
        vstop_vol_input,
    });

    window.open_unique_moon_dialog("order-edit-dialog", cx, move |dialog, _window, cx| {
        let p = MoonPalette::active(cx);
        let content_state = state.clone();
        let footer_state = state.clone();
        let title = {
            let s = state.read(cx);
            let token = s.row.coin.clone();
            let (side, _) = side_label(&s.row, s.executed);
            format!("{} — {token} ({side})", t!("orders.edit.title"))
        };
        order_dialog_chrome(dialog, 470.0, title, cx)
            .content(move |content, _window, cx| content.child(dialog_body(&content_state, cx)))
            .footer(dialog_footer(footer_state, p))
    });
}
