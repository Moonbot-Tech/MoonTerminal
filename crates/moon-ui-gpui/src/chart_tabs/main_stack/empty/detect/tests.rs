//! Dismissal of the empty Main screen's uncommitted settings.

use gpui::AppContext as _;

/// An already queued Blur still invokes the real commit path. The typed value
/// must have lost its owner by then, along with the position selectors.
#[test]
fn lock_drops_empty_main_rule_before_blur() {
    crate::test_support::fixtures::edit_popup(
        concat!(module_path!(), "::lock_drops_empty_main_rule_before_blur"),
        |b, w, cx| {
            let tabs = cx.new(|cx| {
                crate::chart_tabs::ChartTabs::new(
                    b.clone(),
                    "UNIT_01".into(),
                    None,
                    0.,
                    Default::default(),
                    w,
                    cx,
                )
            });
            tabs.read(cx).main.clone().update(cx, |main, cx| {
                main.empty_settings_open = true;
                main.seed_empty_detect(w, cx);
                let input = main.empty_detect.as_ref().unwrap().trades.clone();
                input.update(cx, |field, cx| field.set_value("188", w, cx));
                assert_eq!(input.read(cx).value().to_string(), "188");
            });
            tabs
        },
        |tabs, _, cx| {
            tabs.read(cx).main.clone().update(cx, |main, cx| {
                main.commit_empty_detect(cx);
                assert!(
                    !main.empty_settings_open
                        && main.empty_detect.is_none()
                        && main.empty_places.is_none()
                );
            })
        },
    );
}
