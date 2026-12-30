//! Copies share rendering but have independent wire and table identities.

use gpui::{IntoElement, div};
use moon_ui::MoonDockPanel;

use super::*;

thread_local! {
    static OBSERVERS: Cell<usize> = const { Cell::new(0) };
}

/// Count real feed subscriptions on this test's GPUI thread, including silent sources.
pub(crate) fn subscriptions() -> usize {
    OBSERVERS.get()
}

/// Join the probe to the subscription, so only dropping its actual handle counts as cleanup.
pub(super) fn track(subscription: gpui::Subscription) -> gpui::Subscription {
    OBSERVERS.set(subscriptions() + 1);
    gpui::Subscription::join(
        subscription,
        gpui::Subscription::new(|| OBSERVERS.set(subscriptions() - 1)),
    )
}

/// A legacy panel keeps both its exact dump bytes and its context keys.
#[test]
fn legacy_panel_passes_through_and_copies_are_distinct() {
    let app = crate::test_support::fixtures::visual_app();
    app.update(|cx| {
        let view: Rc<dyn PanelView> = Rc::new(MoonDockPanel::new("Orders", "Orders", |_, _| {
            div().into_any_element()
        }));
        let first = BlockCx::first(BlockKind::Orders, "A");
        assert_eq!(first.table_id("orders-table", false), "orders-table:dock");
        assert_eq!(first.table_id("orders-table", true), "orders-table:win");
        let bare = InstancePanel::wrap(first, view.clone());
        assert!(Rc::ptr_eq(&view, &bare));
        assert_eq!(
            serde_json::to_vec(&view.dump(cx)).expect("original"),
            serde_json::to_vec(&bare.dump(cx)).expect("bare")
        );
        let block = BlockCx {
            preview: None,
            name: "Orders~copy".into(),
            group: "A".into(),
        };
        assert_eq!(
            block.table_id("orders-table", true),
            "orders-table:Orders~copy:win"
        );
        let copy = InstancePanel::wrap(block, view.clone());
        assert_eq!(copy.panel_name(cx).to_string(), "Orders~copy");
        assert_eq!(copy.dump(cx).panel_name, "Orders~copy");
        assert_eq!(copy.tab_name(cx), bare.tab_name(cx));
    });
}
