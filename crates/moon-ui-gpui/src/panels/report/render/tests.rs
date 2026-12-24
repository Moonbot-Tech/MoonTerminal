//! The coin list of the Report filter closes from outside it.

use gpui::{AppContext, Focusable as _};

use crate::panels::report::ReportPanel;
use crate::test_support::{coin_list, fixtures};

/// A layer that covers only this panel, and swallows its presses, must fail.
#[test]
fn the_report_list_closes_from_another_panel() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::the_report_list_closes_from_another_panel"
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
                        cx.new(|cx| ReportPanel::new(backend, "UNIT_01".into(), window, cx))
                    },
                    |report, _, cx| {
                        report.update(cx, |report, cx| {
                            report.coin_popup_open = true;
                            cx.notify();
                        })
                    },
                    |report| report.coin_popup_open,
                    |report, cx| report.coin.read(cx).focus_handle(cx),
                );
            });
        },
    );
}
