//! The market list of the tab strip and of a detached chart window closes from outside it.

use gpui::{AppContext, Focusable as _};
use moon_core::config::ChartBucket;

use super::super::add_stack::AddChartStack;
use super::super::common::{CoinPopupHost as _, LayoutPopupHost as _};
use super::super::detached_host::DetachedChartHost;
use super::super::popup_slot::ChartPopup;
use super::host::GROUP;
use crate::chart_tabs::ChartTabs;
use crate::test_support::{coin_list, fixtures};

/// Closing only by a press on the chart, or Escape heard only from the field, must fail.
#[test]
fn the_tab_strip_list_closes_from_another_panel() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::the_tab_strip_list_closes_from_another_panel"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                coin_list::check(
                    &mut app,
                    &backend.clone(),
                    coin_list::Host::BesideField,
                    |window, cx| {
                        cx.new(|cx| {
                            ChartTabs::new(
                                backend,
                                GROUP.into(),
                                None,
                                0.0,
                                Default::default(),
                                window,
                                cx,
                            )
                        })
                    },
                    |tabs, _, cx| tabs.update(cx, |tabs, cx| tabs.open_coin_popup(cx)),
                    |tabs| tabs.popup_shows(ChartPopup::Coin),
                    |tabs, cx| tabs.coin_field().read(cx).focus_handle(cx),
                );
            });
        },
    );
}

/// The same for a window of its own, whose layers used to start below its header.
#[test]
fn the_detached_window_list_closes_from_another_panel() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::the_detached_window_list_closes_from_another_panel"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                coin_list::check(
                    &mut app,
                    &backend.clone(),
                    coin_list::Host::BesideField,
                    |window, cx| {
                        let shared = ChartBucket::Shared;
                        let stack = cx.new(|_| {
                            AddChartStack::new(
                                backend.clone(),
                                GROUP.into(),
                                1,
                                shared.clone(),
                                0.0,
                                Default::default(),
                            )
                        });
                        cx.new(|cx| {
                            DetachedChartHost::new(
                                stack,
                                backend,
                                GROUP.into(),
                                1,
                                shared,
                                window,
                                cx,
                            )
                        })
                    },
                    |host, _, cx| host.update(cx, |host, cx| host.open_coin_popup(cx)),
                    |host| host.popup_shows(ChartPopup::Coin),
                    |host, cx| host.coin_field().read(cx).focus_handle(cx),
                );
            });
        },
    );
}
