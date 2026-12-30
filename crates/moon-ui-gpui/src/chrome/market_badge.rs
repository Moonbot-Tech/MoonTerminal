//! The header's market badge beside the core selector (#855): the book the active core trades and
//! the token it settles in, as MoonBot's button next to the exchange name names them.
//!
//! A Hyperliquid futures core reads `crypto · USDC` or `xyz · USDC`, a spot core `Crypto · USDC` or
//! `Predict · USDC`, every other venue its quote currency alone (`USDT`, `USDC`, `BTC`).
//!
//! The badge becomes a picker in two cases, each pick asking for confirmation first:
//!
//! - a core that offers several quote currencies (MoonBot 7.73 N11, `ServerInfo::spot_currencies`)
//!   — a spot core, or a Binance futures core offering USDT and USDC — sends
//!   `settings().set_spot_currency()`;
//! - a Hyperliquid futures core of MoonBot 7.73 N13 or later listing several deployers sends
//!   `settings().switch_dex()`. From that build the core refuses while orders or a position remain
//!   on the current deployer, which is what kept the switch out of the terminal before; the
//!   refusal arrives as a log line the feed turns into a toast. The confirmation warns that
//!   MoonBot's report does not keep the deployer, so deployers settling in one currency share a
//!   trade history.
//!
//! An accepted switch of either kind closes every client's session; the core re-initialises on the
//! new market, the terminal closes that core's charts (`backend::market_switch`), and the badge
//! reads the new book and currency from the fresh BaseCheck.

use std::rc::Rc;

use gpui::*;
use moon_ui::{
    MoonButtonVariant, MoonMenuItem, MoonNotification, MoonPopover, MoonPopoverPlacement,
    MoonPopupMenu, MoonRect, MoonSelectorPill, MoonSelectorSegment, MoonSize, MoonTag,
    MoonWindowExt as _,
};
use rust_i18n::t;

use moon_core::feed::ConnStatus;
use moon_core::session::{CoreId, SessionManager};
use moon_core::venue::market::{CoreMarket, Deployer, SpotBook};

use crate::shell::header::Place;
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
///     offered: The core's offered quote currencies, current one included.
///     connected: Whether the core is Ready now.
///
/// Returns:
///     The list to show, in the core's order.
fn switch_choices(offered: &[String], connected: bool) -> Option<&[String]> {
    (connected && offered.len() >= 2).then_some(offered)
}

/// The label of one deployer in the picker: its book caption and the token it settles in, the
/// same `book · base` form the badge itself reads, so deployers that would share a report history
/// are visible as such.
fn deployer_label(deployer: &Deployer) -> String {
    format!(
        "{} · {}",
        book_label(&CoreMarket::Deployer(deployer.name.clone())),
        deployer.token
    )
}

/// What the badge's picker switches.
enum Picker<'a> {
    /// The core's quote currency, among the ones it offers.
    Currency(&'a [String]),
    /// A Hyperliquid futures core's deployer, among the ones it lists.
    Deployer(&'a [Deployer]),
}

/// The picker the badge for `core` draws, or `None` for a plain badge.
///
/// A deployer picker wins over a currency list: a Hyperliquid futures core's currency follows its
/// deployer, so it has no currency list of its own to offer.
fn picker(core: CoreId, session: &SessionManager) -> Option<Picker<'_>> {
    if let Some(deployers) = session.core_deployer_choices(core) {
        return Some(Picker::Deployer(deployers));
    }
    let connected = session
        .store()
        .core(core)
        .is_some_and(|data| matches!(data.status, ConnStatus::Ready));
    // The currency picker shows the account currency; without one there is nothing to draw it
    // with.
    let has_base = session
        .core_base(core)
        .is_some_and(|b| !b.trim().is_empty());
    has_base
        .then(|| switch_choices(session.core_spot_currencies(core), connected))
        .flatten()
        .map(Picker::Currency)
}

/// Whether the badge for `core` is a picker now, the predicate [`market_badge`] draws by.
///
/// Shared with `Shell::reconcile_header_market_picker`, which closes a picker that stopped being
/// drawn; left open, it would pop up by itself the next time the badge becomes a picker.
///
/// Args:
///     core: The header's scoped core, `None` in the Auto Overview.
///     backend: Shared terminal state.
///     cx: Application context.
pub(crate) fn picker_available(core: Option<CoreId>, backend: &Entity<Backend>, cx: &App) -> bool {
    core.is_some_and(|core| picker(core, &backend.read(cx).session).is_some())
}

/// Keep the shelf, measurement and the rendered badge on the same book and base data.
pub(super) fn caption(core: CoreId, session: &SessionManager) -> Option<String> {
    badge_text(
        session.core_market(core).map(book_label),
        session.core_base(core),
    )
}

/// Width of a relocated badge. The static MoonTag and the interactive pill have different chrome.
pub(super) fn width(core: Option<CoreId>, b: &Backend, cx: &App) -> Option<f32> {
    let core = core?;
    let session = &b.session;
    let text = caption(core, session)?;
    Some(if picker(core, session).is_some() {
        picker_width(&text, cx)
    } else {
        design::tag_width(cx, &text)
    })
}

/// Passive face for measuring the market without building or opening a menu.
pub(super) fn badge_face(core: Option<CoreId>, backend: &Backend, cx: &App) -> Option<AnyElement> {
    let core = core?;
    let session = &backend.session;
    let text = caption(core, session)?;
    Some(if picker(core, session).is_some() {
        div()
            .flex_none()
            .w(px(picker_width(&text, cx)))
            .into_any_element()
    } else {
        MoonTag::new()
            .outline()
            .rounded_full()
            .label(text)
            .into_any_element()
    })
}

/// The picker reserves its caret and padding outside the measured label.
fn picker_width(text: &str, cx: &App) -> f32 {
    design::mono_body_text_width(cx, text, 500.) + design::ui_value(cx, 34.)
}

/// Build the header's market badge for the group's active trade core.
///
/// Args:
///     core: The active trade core, `None` in the Auto Overview, which names no single core.
///     backend: Shared terminal state.
///     shell: Placement that owns the picker's open state.
///     open: Whether the badge's picker, currency or deployer, is open.
///     p: Active palette for the picker's label.
///     cx: Application context.
///
/// Returns:
///     The badge, or `None` when there is no core or it has reported nothing to name yet.
pub(crate) fn market_badge(
    core: Option<CoreId>,
    backend: &Entity<Backend>,
    shell: Place,
    open: bool,
    p: moon_ui::MoonPalette,
    cx: &App,
) -> Option<AnyElement> {
    let core = core?;
    let session = &backend.read(cx).session;
    let base = session.core_base(core);
    let text = caption(core, session)?;
    let Some(picker) = picker(core, session) else {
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

    let tip = match picker {
        Picker::Currency(_) => t!("header.market.switch_tip"),
        Picker::Deployer(_) => t!("header.market.dex_switch_tip"),
    }
    .to_string();
    // Built only while open: the header renders continuously and the rows are never seen shut.
    let items: Vec<MoonMenuItem> = if !open {
        Vec::new()
    } else {
        let core_name = session
            .sessions()
            .iter()
            .find(|s| s.id == core)
            .map(|s| crate::display_text::flatten_lines(&s.name))
            .unwrap_or_default();
        match picker {
            Picker::Currency(choices) => {
                currency_items(choices, base, core, &core_name, backend, &shell)
            }
            Picker::Deployer(deployers) => deployer_items(
                deployers,
                session.core_market(core),
                &text,
                core,
                &core_name,
                backend,
                &shell,
            ),
        }
    };

    // Same pill and geometry rules as the core selector beside it: `bounds` takes final pixels,
    // `height` and `radius` design units the pill scales itself. The width is the measured label
    // plus the padding and the caret's reservation.
    let trigger_w = picker_width(&text, cx);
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
    if shell.disabled() {
        return Some(
            div()
                .id("header-market")
                .flex_none()
                .opacity(0.5)
                .tooltip(crate::panels::common::text_tooltip(
                    t!("toolbar.edit_in_group").to_string(),
                ))
                .child(pill)
                .into_any_element(),
        );
    }
    Some(
        div()
            .id("header-market")
            .flex_none()
            .tooltip(crate::panels::common::text_tooltip(tip))
            .child(
                MoonPopover::new("header-market-picker")
                    .placement(MoonPopoverPlacement::BottomStart)
                    .fit_content()
                    .open(open)
                    .on_open_change(move |open, _, cx| {
                        shell.update(open, cx, |shell, cx| shell.set_header_market_open(open, cx));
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

/// The currency picker's rows: every offered currency, the current one checked, a pick of another
/// asking for confirmation.
///
/// Args:
///     choices: The currencies the core offers, current one included.
///     base: The currency the core trades now.
///     core: Core the picker belongs to.
///     core_name: The core's display name, for the question.
///     backend: Shared terminal state.
///     shell: Placement that owns the picker's open state.
fn currency_items(
    choices: &[String],
    base: Option<&str>,
    core: CoreId,
    core_name: &str,
    backend: &Entity<Backend>,
    shell: &Place,
) -> Vec<MoonMenuItem> {
    choices
        .iter()
        .map(|currency| {
            let current = base == Some(currency.as_str());
            let backend = backend.clone();
            let shell = shell.clone();
            let currency = currency.clone();
            let from = base.unwrap_or_default().to_string();
            let core_name = core_name.to_string();
            MoonMenuItem::with_key(format!("header-market-{currency}"), currency.clone())
                .checked(current)
                .on_click(move |_, window, app| {
                    shell.update(false, app, |shell, cx| {
                        shell.set_header_market_open(false, cx)
                    });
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
}

/// The deployer picker's rows: every listed deployer with the token it settles in, the current one
/// checked, a pick of another asking for confirmation.
///
/// Args:
///     deployers: The deployers the core lists.
///     market: The core's book, which names the deployer it trades on.
///     from: The badge's own text, the core's book and currency now, for the question.
///     core: Core the picker belongs to.
///     core_name: The core's display name, for the question.
///     backend: Shared terminal state.
///     shell: Placement that owns the picker's open state.
fn deployer_items(
    deployers: &[Deployer],
    market: Option<&CoreMarket>,
    from: &str,
    core: CoreId,
    core_name: &str,
    backend: &Entity<Backend>,
    shell: &Place,
) -> Vec<MoonMenuItem> {
    deployers
        .iter()
        .map(|deployer| {
            let current = market.is_some_and(|m| m.trades_on_deployer(&deployer.name));
            let label = deployer_label(deployer);
            let backend = backend.clone();
            let shell = shell.clone();
            let request = DexSwitchRequest {
                core,
                core_name: core_name.to_string(),
                from: from.to_string(),
                to_label: label.clone(),
                to_name: deployer.name.clone(),
            };
            MoonMenuItem::with_key(format!("header-market-dex-{}", deployer.name), label)
                .checked(current)
                .on_click(move |_, window, app| {
                    shell.update(false, app, |shell, cx| {
                        shell.set_header_market_open(false, cx)
                    });
                    if !current {
                        confirm_dex_switch(backend.clone(), request.clone(), window, app);
                    }
                })
        })
        .collect()
}

/// One deployer switch the user picked, for its confirmation.
#[derive(Clone)]
struct DexSwitchRequest {
    /// Core to switch.
    core: CoreId,
    /// The core's display name, shown in the question.
    core_name: String,
    /// The core's book and currency now, as the badge reads them.
    from: String,
    /// The picked deployer's row label, book and settlement token.
    to_label: String,
    /// The picked deployer's wire name, sent as is; empty for the main book.
    to_name: String,
}

/// Ask before moving a Hyperliquid futures core to another deployer, then send it.
///
/// The question says what the core does with it — refuses while orders or a position remain on
/// the current deployer, otherwise reconnects every terminal on the new one and this core's charts
/// close — and warns that MoonBot's report does not record the deployer, so deployers settling in
/// one currency share their trade history. The core's refusal arrives later as a toast.
///
/// Args:
///     backend: Shared terminal state; the switch goes through its session.
///     request: The pick.
///     window: Window that hosts the dialog.
///     app: Application context.
fn confirm_dex_switch(
    backend: Entity<Backend>,
    request: DexSwitchRequest,
    window: &mut Window,
    app: &mut App,
) {
    let body = format!(
        "{} {}\n\n{}",
        t!(
            "header.market.dex_switch_question",
            core = request.core_name.as_str(),
            from = request.from.as_str(),
            to = request.to_label.as_str()
        ),
        t!("header.market.dex_switch_note"),
        t!("header.market.dex_switch_report_warning"),
    );
    window.open_unique_moon_dialog("dex-switch-confirm", app, move |dialog, _window, cx| {
        let backend = backend.clone();
        let request = request.clone();
        crate::panels::problem_confirm_dialog(
            dialog,
            t!(
                "header.market.dex_switch_title",
                to = request.to_label.as_str()
            )
            .to_string(),
            body.clone(),
            Rc::from([]),
            "dex-switch",
            // It moves the core's whole market and shares its report history with the new book.
            MoonButtonVariant::Danger,
            cx,
            move |window, app| {
                let sent = backend
                    .read(app)
                    .session
                    .switch_core_deployer(request.core, &request.to_name);
                if let Err(error) = sent {
                    log::warn!(
                        "{} deployer switch not sent: command rejected",
                        moon_core::feed::core_label(request.core)
                    );
                    window.push_notification(
                        MoonNotification::warning(
                            t!(
                                "header.market.dex_switch_not_sent",
                                error = error.to_string()
                            )
                            .to_string(),
                        ),
                        app,
                    );
                }
            },
        )
    });
}

/// Ask before switching a core's quote currency, then send it.
///
/// Used for a spot core and for a Binance futures core alike. The question says what follows,
/// because none of it is undone by switching back: the core reloads its market list and its
/// strategy set (MoonBot keeps one per quote currency), and the terminal closes that core's charts.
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
    window.open_unique_moon_dialog("currency-confirm", app, move |dialog, _window, cx| {
        let backend = backend.clone();
        let to = to.clone();
        crate::panels::problem_confirm_dialog(
            dialog,
            t!("header.market.switch_title", to = to.as_str()).to_string(),
            format!("{question} {}", t!("header.market.switch_note")),
            Rc::from([]),
            "currency-switch",
            // Not destructive, but it reloads the core's markets and closes its charts.
            MoonButtonVariant::Danger,
            cx,
            move |window, app| {
                let sent = backend.read(app).session.set_core_spot_currency(core, &to);
                if let Err(error) = sent {
                    log::warn!("currency switch of core {core} to {to} not sent: {error:#}");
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
