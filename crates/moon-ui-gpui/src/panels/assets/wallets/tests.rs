//! Transfer-target regressions for Assets workspace scope changes.

use moon_core::feed::WalletKind;

use super::{PendingTransfer, pending_transfer_matches_wallet_core, qty_text};

/// Build one pending transfer captured for `core`.
///
/// Args:
///     core: Core identity captured when the dialog opened.
///
/// Returns:
///     Minimal transfer suitable for target-validation tests.
fn pending(core: u64) -> PendingTransfer {
    PendingTransfer {
        core,
        incarnation: 1,
        asset: "USDT".to_string(),
        from: WalletKind::Spot,
        to: WalletKind::Futures,
        free: 1.0,
    }
}

/// `wallets.rs:pending_transfer_matches_wallet_core` must refuse Overview and another Auto core.
///
/// Mutation: accept any `Some` wallet core or treat Overview as the retained Classic core. The
/// corresponding assertion then permits a transfer captured before workspace navigation.
#[test]
fn stale_pending_transfer_cannot_dispatch_after_workspace_change() {
    let transfer = pending(7);

    assert!(pending_transfer_matches_wallet_core(&transfer, Some(7)));
    assert!(!pending_transfer_matches_wallet_core(&transfer, None));
    assert!(!pending_transfer_matches_wallet_core(&transfer, Some(9)));
}

/// `wallets.rs:AssetsView::confirm_transfer` must invoke target validation at dispatch time.
///
/// Mutation: remove the `pending_transfer_matches_wallet_core` call from `confirm_transfer`. The
/// structural assertion fails even though the pure decision helper remains correct but bypassed.
#[test]
fn confirm_transfer_revalidates_pending_core_at_dispatch() {
    let source = include_str!("../wallets.rs");
    let compact: String = source.chars().filter(|ch| !ch.is_whitespace()).collect();

    assert!(
        compact.contains("ifself.wallet_revision!=revision||!pending_transfer_matches_wallet_core(pt,effective_wallet_core)||")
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
