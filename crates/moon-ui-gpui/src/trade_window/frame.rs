//! Fit a replay to the trade itself. The fetched interval can include far more context.

/// Fraction of a FITTED frame left empty on each side. Passed to the chart as its own padding
/// argument, so the fitted interval itself stays exactly the trade.
///
/// A quarter on each side puts the trade across HALF the width — one wheel click out from the
/// trade filling it (a click is a factor of two, `chartdx::input`), which is what the reader
/// asked for after seeing the trade edge to edge: "a little smaller, one click each way".
pub(crate) const FIT_PAD: f32 = 0.25;

/// One trade's own span for fitting: from where its entry order was PLACED, when that is known,
/// to its close.
///
/// The placement is the start of the archived entry line — the first point the core recorded —
/// or, where the archive holds none, the row's own `buysetdatems` (the caller picks, see
/// `traces::rebuild_frozen_orders`); it is used only when it precedes the fill it belongs to; an archive stamp later than the
/// fill is noise, and the fill is the floor. Without a line the fill is the start: a market entry
/// was placed and filled in one instant as far as the picture is concerned.
///
/// Args:
///     entry_set_ms: Where the entry order was placed, when known.
///     entry_fill_ms: The entry fill, Unix milliseconds.
///     close_ms: The close, Unix milliseconds.
///
/// Returns:
///     `(start, end)`, with `start <= end`.
pub(crate) fn trade_span(
    entry_set_ms: Option<i64>,
    entry_fill_ms: i64,
    close_ms: i64,
) -> (i64, i64) {
    let start = entry_set_ms
        .filter(|set| *set < entry_fill_ms)
        .unwrap_or(entry_fill_ms);
    (start.min(close_ms), close_ms.max(start))
}

/// The start of an archived ENTRY line, from the traces the resolver answered with.
///
/// Args:
///     lines: The trade's archived lines.
///
/// Returns:
///     The earliest point of an own entry line, or `None` when the archive holds none.
pub(crate) fn entry_set_ms(lines: &[moon_core::feed::ArchivedOrderTrace]) -> Option<i64> {
    lines
        .iter()
        .filter(|line| line.own && line.kind == moon_core::feed::ArchivedLineKind::Entry)
        .flat_map(|line| line.points.iter().map(|(t, _)| *t))
        .filter(|t| t.is_finite())
        .map(|t| t as i64)
        .min()
}

/// Frame a trade ON ITSELF: its own span, widened to take in the shown neighbours that sit
/// within one trade-length of it.
///
/// The neighbour rule is the reader's own: a neighbour counts when its span touches the subject's
/// span extended by the subject's held time on each side — so a scalp takes in the scalps beside
/// it and a day-long position the day around it, and nothing further, or one distant trade
/// would stretch the frame until the subject was a sliver. Neighbours are offered only while the
/// window shows them; the caller passes none otherwise.
///
/// Args:
///     subject: The subject's own span, from [`trade_span`].
///     neighbours: The shown neighbours' spans, from [`trade_span`] each.
///
/// Returns:
///     The interval to show, or `None` when the subject's span cannot describe one.
pub(crate) fn fit_frame(
    subject: (i64, i64),
    neighbours: impl IntoIterator<Item = (i64, i64)>,
) -> Option<(i64, i64)> {
    let (start, end) = subject;
    if end < start || start <= 0 {
        return None;
    }
    let reach = end - start;
    let (lo, hi) = (start.saturating_sub(reach), end.saturating_add(reach));
    let (mut from, mut to) = (start, end);
    for (n_start, n_end) in neighbours {
        if n_end < n_start || n_end < lo || n_start > hi {
            continue;
        }
        from = from.min(n_start);
        to = to.max(n_end);
    }
    // A same-instant trade is a point. ChartView supplies the minimum visible width.
    Some((from, to))
}

/// The frame a trade window opens on, and the one "Show trade" returns to: the trade itself.
///
/// Use [`FIT_PAD`] around the trade. With the fit switch on, `fitted` (the span
/// widened to the entry placement and the shown neighbours, from [`fit_frame`]) wins once the
/// traces have resolved it; until then, and with the switch off, the trade's own fills frame it.
///
/// Pure on purpose: the constructor, the first publish of a fetch and the "Show trade" button
/// all call it with the same stamps, so whichever data stage lands first — the candle edges or
/// the ticks — the window opens on the same frame the button produces.
///
/// Args:
///     entry_ms: Position open, Unix milliseconds on the display axis.
///     exit_ms: Position close, Unix milliseconds on the display axis.
///     fitted: The fitted frame when the fit switch is on and the traces resolved one.
///
/// Returns:
///     The interval and the padding to show it with, or `None` when the stamps describe none.
pub(crate) fn opening_frame(
    entry_ms: i64,
    exit_ms: i64,
    fitted: Option<(i64, i64)>,
) -> Option<((i64, i64), f32)> {
    fitted
        .or_else(|| fit_frame((entry_ms, exit_ms), []))
        .map(|frame| (frame, FIT_PAD))
}

/// The price scale a trade window opens with: the remembered one, unless it cannot hold the
/// trade's own fills — then Auto, so the opening picture never hides the entry or exit arrow
/// behind a zoom the reader picked for another trade.
///
/// A fixed scale spans `pct` of the price around the view's centre; the fills must fit in
/// HALF of it, so both arrows clear the edges wherever the centre lands between them.
///
/// Args:
///     saved: The remembered scale (a fraction, `0.1` is 10%), `None` for Auto.
///     entry_price: The entry fill price.
///     exit_price: The exit fill price.
///
/// Returns:
///     The scale to apply on open, `None` for Auto.
pub(crate) fn opening_scale(saved: Option<f32>, entry_price: f64, exit_price: f64) -> Option<f32> {
    let pct = saved?;
    let mid = (entry_price + exit_price) / 2.0;
    if !(mid > 0.0) {
        return saved;
    }
    let spread = (entry_price - exit_price).abs() / mid;
    (spread <= f64::from(pct) / 2.0).then_some(pct)
}

/// Returns the fill-centred window `(centre, range)` for the accepted scale, or `None` for Auto
/// or an unusable price. The fills supply both the centre and the scale reference.
pub(super) fn opening_price_window(
    pct: Option<f32>,
    entry_price: f64,
    exit_price: f64,
) -> Option<(f32, f32)> {
    let pct = pct?;
    let center = entry_price.midpoint(exit_price) as f32;
    (center.is_finite() && center > 0.0).then_some((center, center * pct))
}

/// The price band a fitted frame asks the auto-Y fit to include: every price the drawn lines
/// and arrows sit at.
///
/// Args:
///     prices: The subject's — and, while shown and taken in, the neighbours' — entry and exit
///         prices and archived line points.
///
/// Returns:
///     `(min, max)` over the finite positive prices, or `None` when there are none.
pub(crate) fn fit_price_range(prices: impl IntoIterator<Item = f32>) -> Option<(f32, f32)> {
    prices
        .into_iter()
        .filter(|p| p.is_finite() && *p > 0.0)
        .fold(None, |acc: Option<(f32, f32)>, p| match acc {
            None => Some((p, p)),
            Some((lo, hi)) => Some((lo.min(p), hi.max(p))),
        })
}

#[cfg(test)]
mod tests;
