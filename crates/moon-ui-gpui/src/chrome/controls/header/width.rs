//! Visitors are measured without a window. Use the same typography, caps and values as their faces.

use gpui::App;
use moon_core::{config::WorkspaceMode, session::BalanceState, util::fmt};
use moon_ui::{MoonButtonSize, MoonSize};
use rust_i18n::t;

use super::{Ticker, header};
use crate::{Backend, design};

/// Padding and disclosure belong to the pill even when its label is short.
pub(super) fn selector(text: &str, cx: &App) -> f32 {
    let pad = design::CONTROL_TIER.control_metrics().pad_x;
    let caret = MoonButtonSize::tier_icon_size(MoonSize::Xs);
    (design::mono_body_text_width(cx, text, 500.).ceil()
        + design::ui_value(cx, 2. * pad + MoonSize::Xs.control_metrics().gap + caret))
    .ceil()
}

/// A visitor has a content-sized pill and the original upper cap. Overview has no fallback name.
pub(in crate::chrome::controls) fn core(b: &Backend, group: &str, cx: &App) -> f32 {
    let auto = b.workspace_mode(group) == WorkspaceMode::AutoTrading;
    let active = b.scoped_trade_core(group);
    let mut names = b
        .group_cores(group)
        .into_iter()
        .filter(|(id, _)| b.core_displayed_in_group(group, *id))
        .peekable();
    if !auto && names.peek().is_none() {
        return design::tag_width(cx, &t!("header.no_cores")) + design::ui_value(cx, 11.);
    }
    let label = names
        .find(|(id, _)| Some(*id) == active)
        .map(|(_, label)| label)
        .unwrap_or_else(|| {
            if auto {
                t!("workspace.overview").to_string()
            } else {
                "—".into()
            }
        });
    header::core_geometry(&label, f32::INFINITY, cx).1
}

/// Measure the visible mode without allocating the tag or its tooltip.
pub(in crate::chrome::controls) fn trade_mode(emu: bool, cx: &App) -> f32 {
    let label = if emu {
        t!("header.trade_emu")
    } else {
        t!("header.trade_real")
    };
    design::tag_width(cx, &label)
}

/// Round every text child separately so fractional advances cannot wrap a trailing amount.
pub(super) fn balance(value: Option<(BalanceState, f64, f64)>, cx: &App) -> [f32; 2] {
    let text = |s: &str| design::mono_body_text_width(cx, s, 400.).ceil();
    // Keep the visible label in balance_label so the translation inventory still checks it.
    let prefix = text("Balance: ");
    let Some((state, free, total)) = value else {
        return [prefix + text("—"); 2];
    };
    let stale = if state.is_current() {
        0.
    } else {
        text(&format!(" {}", t!("assets.balance_stale")))
    };
    let short =
        prefix + design::mono_body_text_width(cx, &fmt::usd_grouped(free), 600.).ceil() + stale;
    [
        short,
        short + text(&format!(" / {} USDT", fmt::usd_grouped(total))),
    ]
}

/// A missing price has no delta columns. The short form retains the whole currency and price.
pub(super) fn ticker(value: &Ticker, cx: &App) -> [f32; 2] {
    let text = |s: &str| design::mono_body_text_width(cx, s, 400.).ceil();
    let gap = design::ui_value(cx, header::TICKER_GAP);
    let prefix = text(&format!("1 {} =", value.base)) + gap;
    let Some(quote) = value.quote else {
        return [prefix + text("—"); 2];
    };
    let price = header::ticker_price(quote.last, &value.currency);
    let short = prefix + design::mono_body_text_width(cx, &price, 600.).ceil();
    let delta = |caption: &str, v: f64| {
        let amount = fmt::signed_pct(v, 1).map_or_else(|| "—".into(), |(text, _)| text);
        gap + design::mono_caption_text_width(cx, caption, 400.).ceil()
            + design::ui_value(cx, header::DELTA_GAP)
            + text(&amount)
    };
    [
        short,
        short
            + delta(&t!("header.delta_1h"), quote.delta_1h_pct)
            + delta(&t!("header.delta_24h"), quote.delta_24h_pct),
    ]
}
