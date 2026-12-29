//! An actual detached tab with a user-supplied title and no live subscriptions.

use crate::chart_tabs::{AddChartStack, DetachedChartHost};
use crate::persistence::chart_persist::ChartTabSpec;
use gpui::{AnyView, App, AppContext, Entity, Window};
use moon_core::config::ChartBucket;

impl DetachedChartHost {
    /// Exercise both the native window registry and the custom-label path in chart_pane_label.
    pub(crate) fn report_fixture(
        backend: Entity<crate::Backend>,
        suffix: char,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyView {
        let group = "UNIT_01";
        let num = 100_000;
        backend.update(cx, |b, _| {
            let mut tab = ChartTabSpec::new(group.into(), num, ChartBucket::Shared);
            tab.custom_label = Some(format!("TAB_{suffix}"));
            tab.custom_coins = Some(Vec::new());
            b.chart_specs.push(tab);
            b.detached_chart_windows
                .push((group.into(), window.window_handle().downcast().unwrap()));
        });
        let stack = cx.new(|_| {
            AddChartStack::new(backend.clone(), group.into(), num, 0., Default::default())
        });
        cx.new(|cx| {
            Self::new(
                stack,
                backend,
                group.into(),
                num,
                ChartBucket::Shared,
                window,
                cx,
            )
        })
        .into()
    }
}
