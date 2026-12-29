//! Reach the production wallet columns with a transfer snapshot and no transfer command.

use super::{AssetsView, TransferAssetRow, WalletColumnSnapshot, WalletKind};
use gpui::{AnyElement, App, Entity, IntoElement};

impl AssetsView {
    /// Build while armed because the wallet cells are constructed eagerly.
    pub(crate) fn wallet_fixture(
        view: &Entity<Self>,
        row: TransferAssetRow,
        cx: &mut App,
    ) -> AnyElement {
        view.update(cx, |panel, cx| {
            let wallet = WalletColumnSnapshot {
                kind: WalletKind::Spot,
                brand: None,
                total_count: 1,
                rows: vec![row],
            };
            panel.wallets_section(1, &[wallet], cx).into_any_element()
        })
    }
}
