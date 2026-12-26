use super::{ConnectWizardView, ServerCheck};
use gpui::{px, size};

#[test]
fn changing_language_refreshes_primary_and_keeps_the_selected_ip() {
    use crate::test_support::fixtures;
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::changing_language_refreshes_primary_and_keeps_the_selected_ip"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                let handle = app.open_window(size(px(900.), px(600.)), |window, cx| {
                    let view = ConnectWizardView::new(backend, window, cx);
                    let mut check = ServerCheck::parse("");
                    let primary = "192.0.2.1".parse().unwrap();
                    let extra = "192.0.2.2".parse().unwrap();
                    check.egress.systemd = moon_remote::egress::MIN_SYSTEMD;
                    check.egress.primary = Some(primary);
                    check.egress.addresses = vec![primary, extra];
                    view.sync_egress(&check, &[extra], cx);
                    view.egress
                        .update(cx, |state, _| state.set_selected_value(&Some(extra)));
                    rust_i18n::set_locale("ru");
                    view.sync_egress(&check, &[extra], cx);
                    assert_eq!(view.egress.read(cx).selected_value(), Some(&Some(extra)));
                    view.egress
                        .update(cx, |state, _| state.set_selected_value(&None));
                    assert_eq!(
                        view.egress.read(cx).selected_label().unwrap().as_ref(),
                        "Основной — 192.0.2.1"
                    );
                    view
                });
                app.run_until_parked();
                app.update(|cx| {
                    handle
                        .update(cx, |_, window, _| window.remove_window())
                        .unwrap()
                });
            });
        },
    );
}
