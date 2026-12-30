//! Render the retained trade rows without starting the embedded ticker's data readers.

use super::*;

/// The production trade list and focus bar share the same selection.
struct RetainedTrades(Entity<AnalyticsView>);

impl AnalyticsView {
    /// Keep a cash deal selected as the strategy snapshot switches to percent.
    pub(in crate::analytics) fn trade_picture(view: Entity<Self>, cx: &mut App) -> AnyView {
        view.update(cx, |this, cx| {
            this.find_trades(cx);
            let pane = &mut this.ticks[TicksAxis::Backtest].tapes.pane;
            pane.focus_on = Some(pane.trades[0].id);
        });
        cx.new(|_| RetainedTrades(view)).into()
    }
}

impl Render for RetainedTrades {
    /// Install the unit from the current base just as the Analytics root does.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |this, cx| {
            crate::analytics::set_pnl_unit(this.strategy_data.unit());
            let p = MoonPalette::active(cx);
            v_flex()
                .size_full()
                .child(this.trades_bar(true, p, cx))
                .child(this.trades_list(p, cx))
                .children(covers::host_stamp(
                    &this.backend,
                    covers::Host::Analytics,
                    window,
                    cx,
                ))
        })
    }
}
