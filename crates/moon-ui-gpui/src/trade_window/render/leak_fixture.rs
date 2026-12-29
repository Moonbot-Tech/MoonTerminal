//! Render the production trade window with local data and no replay requests.

use super::{
    TickStatus, TickThinning, TradeReplaySource, TradeWindowState, TradeWindowView, traces,
};
use crate::trade_window::{
    Host,
    window::{TradeSeed, build_view},
};
use gpui::{AnyView, App, AppContext, Entity, Window};
use moon_core::db::ChartTradeRecord;

impl TradeWindowView {
    /// Keep the real settings trigger, historical panel, strategy and order captions mounted.
    pub(crate) fn report_fixture(
        backend: Entity<crate::Backend>,
        record: ChartTradeRecord,
        strategy: String,
        window: &Window,
        cx: &mut App,
    ) -> AnyView {
        let handle = window.window_handle();
        backend.update(cx, |b, _| {
            b.trade_windows.push((
                (record.core_uid, record.record_id),
                handle.downcast().unwrap(),
            ));
        });
        let host = Host::Window {
            window_id: handle.window_id(),
            taskbar_hide: crate::window::windowing::TaskbarHideTask::idle(),
            cascade_px: 0.,
            ground: crate::design::FacetGround::new(moon_ui::MoonPalette::active(cx).chart_bg),
        };
        let seed = TradeSeed {
            report_source: None,
            report_details: None,
            prepared: crate::chartdx::trade_history_sync::PreparedTradeHistory::new(
                &[],
                record.core_uid,
                backend
                    .read(cx)
                    .report_axis(&crate::chartdx::axes::display_zone()),
                Default::default(),
            ),
            record,
            meta: Default::default(),
            history: Vec::new(),
            neighbours: Vec::new(),
            market: "XALPHA".into(),
            stamps: ("10:00".into(), "10:01".into()),
            ticker: None,
        };
        cx.new(|cx| {
            let (mut view, _) = build_view(&backend, seed, host, cx);
            view.live_strategy_name = Some(strategy);
            view.state = TradeWindowState::Ready {
                source: TradeReplaySource::Klines1m,
                tf_min: 1,
                tick_status: TickStatus::Disabled,
                thinning: TickThinning::Raw,
                partial: false,
                ends: false,
                brand: None,
            };
            view.traces = traces::TraceState::Drawn {
                own: 17,
                inherited: 3,
            };
            view
        })
        .into()
    }
}
