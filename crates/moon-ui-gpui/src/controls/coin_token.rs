//! Coin-list tokens shared by the strategy field reveal and the shell blacklist strips.
//!
//! Splitting follows [`moon_core::symbol::coin_list`]: trimmed tokens, ASCII-case-insensitive
//! match, split per list — commas only for the core-wide list ([`split_coin_token`]), every
//! strategy-list separator for a strategy field ([`split_strategy_coin_token`]). A pair such as
//! `XALPHAUSDT` is a different token from `XALPHA`. The strip windows around the matching token
//! so a clipped row still shows it.

use std::time::Instant;

use gpui::{
    AnyElement, App, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Styled,
    div,
};
use moon_ui::{MoonPalette, h_flex};

use crate::design;

/// Split the comma list into nonempty trimmed slices, marking exact coin matches.
/// Args:
///     text: Comma-separated coin list, in the core's own spelling.
///     coin: Token to mark. Compared with [`str::eq_ignore_ascii_case`] after trimming.
///
/// Returns:
///     One entry per non-empty token, in list order. The bool is true only for that token.
pub(crate) fn split_coin_token<'a>(text: &'a str, coin: &str) -> Vec<(&'a str, bool)> {
    text.split(',')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(|token| (token, token.eq_ignore_ascii_case(coin)))
        .collect()
}

/// [`split_coin_token`] for a strategy coin list, whose entries may be separated by spaces,
/// semicolons or line breaks as well as commas.
///
/// The ranges come from [`moon_core::symbol::coin_list::strategy_entries`], the splitter the
/// reveal's "listed" decision and the Remove button use, so a field the reveal marks always has
/// its hit token here: `ANC GALA` split on commas would be one token and paint no coin amber.
///
/// Args:
///     text: Strategy list text, in the core's own spelling.
///     coin: Token to mark, compared with [`str::eq_ignore_ascii_case`].
///
/// Returns:
///     One entry per entry of the list, in list order. The bool is true only for that token.
pub(crate) fn split_strategy_coin_token<'a>(text: &'a str, coin: &str) -> Vec<(&'a str, bool)> {
    moon_core::symbol::coin_list::strategy_entries(text)
        .map(|range| {
            let token = &text[range];
            (token, token.eq_ignore_ascii_case(coin))
        })
        .collect()
}

/// How long a blacklist or field outline takes to fade out.
pub(crate) const FLASH_MS: f32 = 1_200.0;

/// Outline strength for a flash that started at `started`.
///
/// Args:
///     started: Instant the reveal was applied.
///
/// Returns:
///     Zero once [`FLASH_MS`] has elapsed, otherwise the remaining fraction.
pub(crate) fn flash_alpha(started: Instant) -> f32 {
    let elapsed = started.elapsed().as_secs_f32() * 1000.0;
    if elapsed >= FLASH_MS {
        0.0
    } else {
        1.0 - elapsed / FLASH_MS
    }
}

/// One piece of a token strip that keeps the matching coin on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CoinTokenPiece<'a> {
    /// Leading tokens that would have pushed the hit past the budget.
    Ellipsis,
    /// A trimmed token. `hit` is true only for the coin the strip was asked to show.
    Token { text: &'a str, hit: bool },
}

/// Window `tokens` so the hit stays inside `budget_chars`.
///
/// `None` draws every token. A budget that already reaches the hit keeps the prefix and lets
/// the row clip the tail. A budget that does not reach the hit drops the leading tokens and
/// puts an ellipsis in their place, keeping the hit and as many tokens just before it as fit.
///
/// Args:
///     tokens: Trimmed tokens in list order. At most one is the hit.
///     budget_chars: Character budget, counting token characters, commas, and a leading ellipsis.
///
/// Returns:
///     Pieces in draw order. The hit is present whenever `tokens` contained one.
pub(crate) fn window_coin_tokens<'a>(
    tokens: &'a [(&'a str, bool)],
    budget_chars: Option<usize>,
) -> impl Iterator<Item = CoinTokenPiece<'a>> {
    let mut start = 0;
    if let Some(budget) = budget_chars
        && let Some(hit) = tokens.iter().position(|(_, hit)| *hit)
    {
        start = hit;
        let mut used = tokens[hit].0.chars().count();
        for i in (0..hit).rev() {
            used += 1 + tokens[i].0.chars().count();
            if used > budget {
                break;
            }
            // A clipped prefix needs an ellipsis and a comma. The whole list needs neither.
            if i == 0 || used + 2 <= budget {
                start = i;
            }
        }
    }
    (start > 0)
        .then_some(CoinTokenPiece::Ellipsis)
        .into_iter()
        .chain(
            tokens[start..]
                .iter()
                .map(|&(text, hit)| CoinTokenPiece::Token { text, hit }),
        )
}

/// How many mono glyphs fit in `width` at `size`.
///
/// A mono glyph is taken as six tenths of the font size. The budget is floored so the hit is
/// not planned into a width the row will clip.
fn char_budget(width: Pixels, size: Pixels) -> usize {
    let glyph = f32::from(size) * 0.6;
    if glyph <= 0.0 {
        return 1;
    }
    (f32::from(width) / glyph).floor().max(1.0) as usize
}

/// Mono token strip for a comma-separated coin list, with the matching token in amber.
///
/// Commas are drawn between pieces. When `max_width` is set, tokens before the hit that would
/// not fit are replaced by an ellipsis so the hit stays in the row.
///
/// Args:
///     text: Comma-separated list, in the core's own spelling.
///     coin: Token painted amber.
///     size: Font size of every piece.
///     max_width: Row cap. `None` draws every token.
///     cx: Application context for the palette.
///
/// Returns:
///     The strip element. The hit token carries the `coin-bl-token` selector.
pub(crate) fn coin_token_strip(
    text: &str,
    coin: &str,
    size: Pixels,
    max_width: Option<Pixels>,
    cx: &App,
) -> AnyElement {
    token_strip(&split_coin_token(text, coin), size, max_width, cx)
}

/// [`coin_token_strip`] for a strategy coin list, split by [`split_strategy_coin_token`].
///
/// The pieces are drawn with commas between them like the core-wide strip: the strip names the
/// entries, and the field's own spelling is the input shown beside it.
///
/// Args:
///     text: Strategy list text, in the core's own spelling.
///     coin: Token painted amber.
///     size: Font size of every piece.
///     max_width: Row cap. `None` draws every token.
///     cx: Application context for the palette.
///
/// Returns:
///     The strip element. The hit token carries the `coin-bl-token` selector.
pub(crate) fn strategy_coin_token_strip(
    text: &str,
    coin: &str,
    size: Pixels,
    max_width: Option<Pixels>,
    cx: &App,
) -> AnyElement {
    token_strip(&split_strategy_coin_token(text, coin), size, max_width, cx)
}

/// Draw trimmed tokens as a windowed strip.
fn token_strip(
    tokens: &[(&str, bool)],
    size: Pixels,
    max_width: Option<Pixels>,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let budget = max_width.map(|width| char_budget(width, size));
    let pieces = window_coin_tokens(tokens, budget);
    let mut row = h_flex()
        .flex_none()
        .items_center()
        .min_w_0()
        .overflow_hidden()
        .font_family(design::mono());
    if let Some(width) = max_width {
        row = row.max_w(width);
    }
    let mut first = true;
    for piece in pieces {
        if !first {
            row = row.child(
                div()
                    .flex_none()
                    .text_size(size)
                    .text_color(design::moon(p.text_muted))
                    .child(","),
            );
        }
        first = false;
        match piece {
            CoinTokenPiece::Ellipsis => {
                row = row.child(
                    div()
                        .flex_none()
                        .text_size(size)
                        .text_color(design::moon(p.text_muted))
                        .child("\u{2026}"),
                );
            }
            CoinTokenPiece::Token { text, hit } => {
                let token_el = div()
                    .flex_none()
                    .text_size(size)
                    .font_weight(if hit {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(design::moon(if hit { p.amber } else { p.text }));
                row = row.child(if hit {
                    token_el
                        .id("coin-bl-token")
                        .debug_selector(|| "coin-bl-token".into())
                        .child(text.to_string())
                        .into_any_element()
                } else {
                    token_el.child(text.to_string()).into_any_element()
                });
            }
        }
    }
    row.into_any_element()
}

#[cfg(test)]
mod tests;
