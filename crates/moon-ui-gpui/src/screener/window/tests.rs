//! The tab's controls and the window's settings have independent lifetimes.

use gpui::AppContext as _;

/// A pending settings popup cannot cover an editor or survive cancellation.
#[test]
fn lock_dismisses_screener_settings() {
    crate::test_support::fixtures::edit_popup(
        concat!(module_path!(), "::lock_dismisses_screener_settings"),
        |b, w, cx| {
            // The first-run tour would dismiss the gear before edit entry.
            b.update(cx, |b, _| {
                b.layout.tour.get_or_insert_default().screener_seen = true
            });
            cx.new(|cx| {
                let mut view = super::ScreenerWindow::new(b.clone(), w, cx);
                view.settings_open = true;
                view
            })
        },
        |view, _, cx| assert!(!view.read(cx).settings_open),
    );
}
