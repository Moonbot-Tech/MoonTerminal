//! Transfer-target regressions for Assets workspace scope changes.

use super::qty_text;

/// Use an invalid amount to exercise the real dialog checks without sending any transfer.
#[test]
fn returning_to_the_same_wallet_does_not_restore_an_old_confirmation() {
    use super::{AssetDrag, AssetsScope, AssetsView, WalletKind};
    use crate::test_support::fixtures;
    use gpui::{AppContext as _, px, size};

    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::returning_to_the_same_wallet_does_not_restore_an_old_confirmation"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
                let _window = app.open_window(size(px(800.), px(600.)), |window, cx| {
                    let view = cx.new(|cx| {
                        AssetsView::new(backend.clone(), AssetsScope::All, true, true, window, cx)
                    });
                    view.update(cx, |view, cx| {
                        let b = backend.read(cx);
                        view.selected_core = Some(1);
                        view.rebuild_wallet_cache(b);
                        let drag = AssetDrag {
                            core: 1,
                            revision: view.wallet_revision,
                            incarnation: b.session.store().core(1).unwrap().operation_incarnation(),
                            from: WalletKind::Spot,
                            asset: "USDT".into(),
                            free: 1.0,
                        };
                        let refusal = |view: &AssetsView, source: &AssetDrag| {
                            view.confirm_transfer(source, WalletKind::Futures, "", cx)
                                .unwrap_err()
                                .to_string()
                        };
                        let bad_amount = rust_i18n::t!("assets.order_dialog.bad_size");
                        let changed = rust_i18n::t!("assets.transfer_changed");
                        assert_eq!(refusal(view, &drag), bad_amount);
                        let stale = AssetDrag {
                            incarnation: drag.incarnation.wrapping_add(1),
                            ..drag.clone()
                        };
                        assert_eq!(refusal(view, &stale), changed);
                        view.selected_core = Some(2);
                        assert_eq!(refusal(view, &drag), changed);
                        view.rebuild_wallet_cache(b);
                        view.selected_core = Some(1);
                        view.rebuild_wallet_cache(b);
                        assert_eq!(refusal(view, &drag), changed);
                    });
                    moon_ui::Root::new(view, window, cx)
                });
            })
        },
    );
}

/// Breakage: `qty_text` printing `150.25 / 150.25` — the repeated figure is what pushes a narrow
/// column's quantity into an ellipsis; and merging two DIFFERENT figures would hide locked coins.
#[test]
fn a_quantity_prints_once_when_available_equals_total() {
    assert_eq!(qty_text(150.25, 150.25), "150.2");
    assert_eq!(qty_text(250.5, 400.75), "250.5 / 400.7");
    // A difference below the printed places is not a different quantity.
    assert_eq!(qty_text(1.2341, 1.2342), "1.234");
    assert_eq!(qty_text(0.0, 5.0), "0.0 / 5.0");
}
