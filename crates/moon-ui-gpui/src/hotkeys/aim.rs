//! Which market a trading key acts on: the fixed book or chart under the pointer, else what the window
//! stands for. A window that shows several charts stands for none of them, and the key says so.

use gpui::{App, Entity};
use moon_core::session::CoreId;

use super::{HotkeyAction, hovered_chart, warn_in_active_window};
use crate::Backend;

/// Exit keys follow the authority of the pane that supplied the market.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExitScope {
    Workspace,
    Independent,
    Covered,
}

/// What a window or a chart tab offers a trading key while the pointer is on no chart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum WindowTarget {
    /// The one chart the key can mean.
    Market((CoreId, String)),
    /// Several charts and none of them leads: only the pointer can choose.
    SeveralCharts,
    /// No chart at all.
    #[default]
    NoChart,
}

impl WindowTarget {
    /// The market, when there is exactly one to act on.
    pub(crate) fn market(self) -> Option<(CoreId, String)> {
        match self {
            Self::Market(market) => Some(market),
            Self::SeveralCharts | Self::NoChart => None,
        }
    }
}

impl From<Option<(CoreId, String)>> for WindowTarget {
    fn from(market: Option<(CoreId, String)>) -> Self {
        market.map_or(Self::NoChart, Self::Market)
    }
}

impl HotkeyAction {
    /// Whether [`super::apply`] sends this action to a core for one market. New Long and New Short
    /// do too, by a route of their own ([`super::new_long`]).
    pub(crate) fn addresses_market(self) -> bool {
        matches!(
            self,
            Self::CancelBuy
                | Self::PanicSell
                | Self::PanicSellOne
                | Self::JoinSells
                | Self::ClickImmunity { .. }
                | Self::SplitOrder { .. }
                | Self::ShiftOrder { .. }
        )
    }
}

/// Prefer the chart under the pointer when its core belongs to the window's group.
pub(super) fn select_target(
    hovered: Option<(CoreId, String)>,
    hovered_belongs_to_group: bool,
    window: WindowTarget,
) -> WindowTarget {
    hovered
        .filter(|_| hovered_belongs_to_group)
        .map_or(window, WindowTarget::Market)
}

/// The market a key pressed in a window of `group` acts on.
///
/// Args:
///     backend: Shared state holding the hovered chart.
///     group: Group of the window that holds the keyboard.
///     window: What that window offers with the pointer on no chart.
///     authority: Whether the fallback belongs to the workspace or to a numbered stack.
///     press: The key press and its repeat state.
///     recipient: Keyboard window, which may also own the painted book.
///     cx: Application context.
///
/// Returns:
///     The pointed chart's market, else the window target. A stale chart consumes
///     the press without redirecting it to the keyboard window.
pub(crate) fn aimed_target(
    backend: &Entity<Backend>,
    group: &str,
    window: WindowTarget,
    authority: ExitScope,
    press: &super::HotkeyPress,
    recipient: &gpui::Window,
    cx: &mut App,
) -> Option<WindowTarget> {
    if let Some(result) =
        crate::panels::ExchangeBooksPanel::fixed_market(backend, group, recipient, cx)
    {
        return match result {
            Ok(market) => Some(WindowTarget::Market(market)),
            Err(reason) => {
                if !press.repeat {
                    warn_in_active_window(cx, reason);
                }
                None
            }
        };
    }
    let chart = hovered_chart(backend, cx);
    let hovered = chart
        .as_ref()
        .and_then(|panel| panel.read(cx).target_at_cursor());
    let b = backend.read(cx);
    let in_group = hovered
        .as_ref()
        .is_some_and(|(core, _)| b.core_belongs_to_group(group, *core));
    let target = select_target(hovered, in_group, window);
    let scope = if in_group {
        chart
            .as_ref()
            .and_then(|panel| panel.read(cx).main_workspace())
    } else if authority == ExitScope::Covered {
        if !press.repeat {
            warn_in_active_window(
                cx,
                rust_i18n::t!("hotkeys.market_entry.no_market").to_string(),
            );
        }
        return None;
    } else {
        (authority == ExitScope::Workspace).then_some(group)
    };
    if let WindowTarget::Market((core, market)) = &target
        && !b.workspace_action_allows_core(scope, *core)
    {
        if !press.repeat {
            warn_in_active_window(
                cx,
                rust_i18n::t!("errors.order_scope", market = market).to_string(),
            );
        }
        return None;
    }
    Some(target)
}

/// Refuse a market key that cannot tell which of several charts is meant.
///
/// Args:
///     action: The resolved action.
///     target: Its target, by [`aimed_target`].
///     repeat: Whether a held key repeats the press, which is spent without repeating the words.
///     cx: Application context used to show the reason.
///
/// Returns:
///     Whether the press was refused, and so spent.
pub(crate) fn refuse_several_charts(
    action: HotkeyAction,
    target: &WindowTarget,
    repeat: bool,
    cx: &mut App,
) -> bool {
    if !action.addresses_market() || *target != WindowTarget::SeveralCharts {
        return false;
    }
    if !repeat {
        say_several_charts(cx);
    }
    true
}

/// The one sentence every market key says on a tab of several charts.
pub(super) fn say_several_charts(cx: &mut App) {
    log::warn!("hotkey: several charts and the pointer on none of them, nothing sent");
    warn_in_active_window(cx, rust_i18n::t!("hotkeys.several_charts").to_string());
}

#[cfg(test)]
mod tests;
