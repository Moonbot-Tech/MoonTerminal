//! Reach the production wallet columns with a transfer snapshot and no transfer command.

use super::{AssetsView, TransferAssetRow, WalletColumnSnapshot, WalletKind};
use gpui::{AnyElement, App, Entity, IntoElement, ParentElement, Styled};

impl AssetsView {
    /// Build while armed because the wallet cells are constructed eagerly.
    pub(crate) fn wallet_fixture(
        view: &Entity<Self>,
        row: TransferAssetRow,
        cx: &mut App,
    ) -> AnyElement {
        view.update(cx, |panel, cx| {
            let second = row.amount > 62.;
            panel.cached_compact_cores =
                vec![if second { "COMPACT_B" } else { "COMPACT_A" }.into()];
            panel.min_value_usd = if second { 782.25 } else { 781.25 };
            let wallet = WalletColumnSnapshot {
                kind: WalletKind::Spot,
                brand: None,
                total_count: 1,
                rows: vec![row],
            };
            let filtered = WalletColumnSnapshot {
                kind: WalletKind::Futures,
                brand: None,
                total_count: 1,
                rows: Vec::new(),
            };
            moon_ui::v_flex()
                .size_full()
                .child(panel.compact_note(cx).expect("compact core list"))
                .child(panel.wallets_section(1, &[wallet, filtered], cx))
                .into_any_element()
        })
    }
}
