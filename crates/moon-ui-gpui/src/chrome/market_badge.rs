//! The header's market badge beside the core selector (#855): the book the active core trades and
//! the token it settles in, as MoonBot's button next to the exchange name names them.
//!
//! A Hyperliquid futures core reads `crypto · USDC` or `xyz · USDC`, a spot core `Crypto · USDC` or
//! `Predict · USDC`, every other venue its quote currency alone (`USDT`, `USDC`, `BTC`).
//!
//! A spot core that offers several quote currencies (MoonBot 7.73 N11, `ServerInfo::spot_currencies`)
//! gets a picker instead of a plain badge: a pick asks for confirmation and sends
//! `settings().set_spot_currency()`. The core then reloads its market list, every client
//! re-initialises, and the terminal closes that core's charts (`backend::market_switch`). A
//! Hyperliquid book stays read-only: switching a live core's book mixes its trades in one report
//! history and leaves positions on the old book unwatched, so a core meant for another book is a
//! separate core.

use std::rc::Rc;

use gpui::*;
use moon_ui::{
    MoonButtonVariant, MoonMenuItem, MoonNotification, MoonPopover, MoonPopoverPlacement,
    MoonPopupMenu, MoonRect, MoonSelectorPill, MoonSelectorSegment, MoonSize, MoonTag,
    MoonWindowExt as _,
};
use rust_i18n::t;

use moon_core::feed::ConnStatus;
use moon_core::session::CoreId;
use moon_core::venue::market::{CoreMarket, SpotBook};

use crate::shell::Shell;
use crate::{Backend, design};

/// The caption of a book: MoonBot's `crypto` for the main perp book, whose wire name is empty, the
/// deployer's wire name otherwise, or a spot book's name.
fn book_label(market: &CoreMarket) -> String {
    match market {
        CoreMarket::Deployer(name) if name.is_empty() => t!("header.market.main_book").to_string(),
        CoreMarket::Deployer(name) => name.clone(),
        CoreMarket::Spot(SpotBook::Crypto) => t!("header.market.spot_crypto").to_string(),
        CoreMarket::Spot(SpotBook::Predict) => t!("header.market.spot_predict").to_string(),
    }
}

/// What the badge reads.
///
/// Args:
///     book: The core's book caption, for a Hyperliquid core.
///     base: The core's account currency from BaseCheck.
///
/// Returns:
///     `book · base`, either part alone when the other is unknown; `None` when both are.
fn badge_text(book: Option<String>, base: Option<&str>) -> Option<String> {
    let base = base.map(str::trim).filter(|b| !b.is_empty());
    match (book, base) {
        (Some(book), Some(base)) => Some(format!("{book} · {base}")),
        (Some(book), None) => Some(book),
        (None, Some(base)) => Some(base.to_string()),
        (None, None) => None,
    }
}

/// The currencies the badge offers to switch to, or `None` when it stays a plain badge.
///
/// A list of one is no choice, and a core that is not connected would drop the request (the
/// session refuses it), so neither gets a picker that cannot act.
///
/// Args:
///     offered: The core's offered spot currencies, current one included.
///     connected: Whether the core is Ready now.
///
/// Returns:
///     The list to show, in the core's order.
fn switch_choices(offered: &[String], connected: bool) -> Option<&[String]> {
    (connected && offered.len() >= 2).then_some(offered)
}

/// Whether the badge for `core` is a currency picker now, the predicate [`market_badge`] draws by.
///
/// Shared with `Shell::reconcile_header_market_picker`, which closes a picker that stopped being
/// drawn; left open, it would pop up by itself the next time the badge becomes a picker.
///
/// Args:
///     core: The header's scoped core, `None` in the Auto Overview.
///     backend: Shared terminal state.
///     cx: Application context.
pub(crate) fn picker_available(core: Option<CoreId>, backend: &Entity<Backend>, cx: &App) -> bool {
    let Some(core) = core else {
        return false;
    };
    let session = &backend.read(cx).session;
    let connected = session
        .store()
        .core(core)
        .is_some_and(|data| matches!(data.status, ConnStatus::Ready));
    // The picker shows the account currency; without one there is nothing to draw it with.
    session
        .core_base(core)
        .is_some_and(|b| !b.trim().is_empty())
        && switch_choices(session.core_spot_currencies(core), connected).is_some()
}

/// Build the header's market badge for the group's active trade core.
///
/// Args:
///     core: The active trade core, `None` in the Auto Overview, which names no single core.
///     backend: Shared terminal state.
///     shell: Shell that owns the picker's open state.
///     open: Whether the currency picker is open.
///     p: Active palette for the picker's label.
///     cx: Application context.
///
/// Returns:
///     The badge, or `None` when there is no core or it has reported nothing to name yet.
pub(crate) fn market_badge(
    core: Option<CoreId>,
    backend: &Entity<Backend>,
    shell: Entity<Shell>,
    open: bool,
    p: moon_ui::MoonPalette,
    cx: &App,
) -> Option<AnyElement> {
    let core = core?;
    let session = &backend.read(cx).session;
    let base = session.core_base(core);
    let text = badge_text(session.core_market(core).map(book_label), base)?;
    if !picker_available(Some(core), backend, cx) {
        return Some(
            div()
                .id("header-market")
                .flex_none()
                .tooltip(crate::panels::common::text_tooltip(
                    t!("header.market.tip").to_string(),
                ))
                .child(MoonTag::new().outline().rounded_full().label(text))
                .into_any_element(),
        );
    };

    let choices = session.core_spot_currencies(core);
    // Built only while open: the header renders continuously and the rows are never seen shut.
    let items: Vec<MoonMenuItem> = if open {
        let core_name = session
            .sessions()
            .iter()
            .find(|s| s.id == core)
            .map(|s| crate::display_text::flatten_lines(&s.name))
            .unwrap_or_default();
        choices
            .iter()
            .map(|currency| {
                let current = base == Some(currency.as_str());
                let backend = backend.clone();
                let shell = shell.clone();
                let currency = currency.clone();
                let from = base.unwrap_or_default().to_string();
                let core_name = core_name.clone();
                MoonMenuItem::with_key(format!("header-market-{currency}"), currency.clone())
                    .checked(current)
                    .on_click(move |_, window, app| {
                        shell.update(app, |shell, cx| shell.set_header_market_open(false, cx));
                        if !current {
                            confirm_switch(
                                backend.clone(),
                                core,
                                core_name.clone(),
                                from.clone(),
                                currency.clone(),
                                window,
                                app,
                            );
                        }
                    })
            })
            .collect()
    } else {
        Vec::new()
    };

    // Same pill and geometry rules as the core selector beside it: `bounds` takes final pixels,
    // `height` and `radius` design units the pill scales itself. The width is the measured label
    // plus the padding and the caret's reservation.
    let trigger_w = design::ui_text_width_zoomed(cx, &text, design::BODY_TEXT, 500.0, true)
        + design::ui_value(cx, 34.0);
    let trigger_h = design::action_control_h_value(cx);
    let trigger_h_units = trigger_h / design::ui_value(cx, 1.0);
    let pill = div()
        .relative()
        .flex_none()
        .w(px(trigger_w))
        .h(px(trigger_h))
        .child(
            MoonSelectorPill::new("header-market-pill")
                .bounds(MoonRect::new(0.0, 0.0, trigger_w, trigger_h))
                .height(trigger_h_units)
                .radius(trigger_h_units / 2.0)
                .caret(true)
                .segment(
                    MoonSelectorSegment::new(text)
                        .color(p.text)
                        .weight(500.0)
                        .font_size(design::body_font_base(cx, 0.0)),
                )
                .render(),
        );
    Some(
        div()
            .id("header-market")
            .flex_none()
            .tooltip(crate::panels::common::text_tooltip(
                t!("header.market.switch_tip").to_string(),
            ))
            .child(
                MoonPopover::new("header-market-picker")
                    .placement(MoonPopoverPlacement::BottomStart)
                    .fit_content()
                    .open(open)
                    .on_open_change(move |open, _, cx| {
                        shell.update(cx, |shell, cx| shell.set_header_market_open(open, cx));
                    })
                    .trigger(pill)
                    .content(
                        MoonPopupMenu::new("header-market-menu")
                            .fit_width(120.0, 320.0)
                            .size(MoonSize::Xs)
                            .mono(true)
                            .items(items)
                            .render(),
                    ),
            )
            .into_any_element(),
    )
}

/// Ask before switching a core's spot currency, then send it.
///
/// The question says what follows, because none of it is undone by switching back: the core
/// reloads its market list and its strategy set (MoonBot keeps one per quote currency), and the
/// terminal closes that core's charts.
///
/// Args:
///     backend: Shared terminal state; the switch goes through its session.
///     core: Core to switch.
///     core_name: The core's display name, shown in the question.
///     from: The currency it trades now, for the question.
///     to: The currency picked.
///     window: Window that hosts the dialog.
///     app: Application context.
fn confirm_switch(
    backend: Entity<Backend>,
    core: CoreId,
    core_name: String,
    from: String,
    to: String,
    window: &mut Window,
    app: &mut App,
) {
    let question = t!(
        "header.market.switch_question",
        core = core_name.as_str(),
        from = from.as_str(),
        to = to.as_str()
    )
    .to_string();
    window.open_unique_moon_dialog("spot-currency-confirm", app, move |dialog, _window, cx| {
        let backend = backend.clone();
        let to = to.clone();
        crate::panels::problem_confirm_dialog(
            dialog,
            t!("header.market.switch_title", to = to.as_str()).to_string(),
            format!("{question} {}", t!("header.market.switch_note")),
            Rc::from([]),
            "spot-currency",
            // Not destructive, but it reloads the core's markets and closes its charts.
            MoonButtonVariant::Danger,
            cx,
            move |window, app| {
                let sent = backend.read(app).session.set_core_spot_currency(core, &to);
                if let Err(error) = sent {
                    log::warn!("spot currency switch of core {core} to {to} not sent: {error:#}");
                    window.push_notification(
                        MoonNotification::warning(
                            t!("header.market.switch_not_sent", error = error.to_string())
                                .to_string(),
                        ),
                        app,
                    );
                }
            },
        )
    });
}

#[cfg(test)]
mod tests;
