use super::{AccountReading, BalanceFigures, ReportedWallet, TotalMember, fold_accounts};
use crate::account::AccountIdentity;
use crate::config::TotalMode;
use crate::session::BalanceState;
use crate::venue::{AccountMergeKey, Brand, MarketKind, Venue, merge_key};

/// Merge key of a core on `brand`/`kind` logged into `account`.
fn key(brand: Brand, kind: MarketKind, account: &str) -> Option<AccountMergeKey> {
    merge_key(
        Some(Venue { brand, kind }),
        AccountIdentity::from_auth(account, "", 0),
    )
}

/// Merge key of a Binance core logged into `uid`.
fn binance(kind: MarketKind, uid: i64) -> Option<AccountMergeKey> {
    merge_key(
        Some(Venue {
            brand: Brand::Binance,
            kind,
        }),
        AccountIdentity::from_auth("", "", uid),
    )
}

/// A live core with `total` as both its free and total figure.
fn member(name: &str, total: f64, merge: Option<AccountMergeKey>, mode: TotalMode) -> TotalMember {
    TotalMember {
        name: name.to_string(),
        reading: AccountReading {
            figures: BalanceFigures {
                state: BalanceState::Live,
                free: total,
                total,
            },
            ..AccountReading::default()
        },
        merge,
        mode,
    }
}

/// Totals of the rows that reach the sum, in order.
fn totals(members: &[TotalMember]) -> Vec<f64> {
    fold_accounts(members)
        .rows
        .iter()
        .map(|r| r.total)
        .collect()
}

/// Breakage: `fold.rs::fold_accounts` never matching an existing group — two cores on one
/// account would both be summed and the footer would double that account's money. Also pins
/// which reading is counted: the larger total, the earlier one on a tie.
#[test]
fn two_auto_cores_on_one_account_count_once_at_the_larger_reading() {
    let k = key(Brand::Bybit, MarketKind::Futures, "acct-a");
    let out = fold_accounts(&[
        member("core-a", 100.0, k.clone(), TotalMode::Auto),
        member("core-b", 101.0, k.clone(), TotalMode::Auto),
    ]);
    assert_eq!(
        out.rows.iter().map(|r| r.total).collect::<Vec<_>>(),
        [101.0]
    );
    assert_eq!(out.folded.len(), 1);
    assert_eq!(out.folded[0].kept, "core-b");
    assert_eq!(out.folded[0].folded, ["core-a"]);
    assert_eq!(out.folded[0].brand, Some(Brand::Bybit));

    let tie = fold_accounts(&[
        member("core-a", 100.0, k.clone(), TotalMode::Auto),
        member("core-b", 100.0, k, TotalMode::Auto),
    ]);
    assert_eq!(
        tie.folded[0].kept, "core-a",
        "a tie keeps the earliest core"
    );
}

/// Breakage: `fold_accounts` grouping every `Auto` core regardless of key — two different
/// accounts would collapse into one and the total would drop an account.
#[test]
fn different_accounts_are_summed_apart() {
    assert_eq!(
        totals(&[
            member(
                "core-a",
                10.0,
                key(Brand::Bybit, MarketKind::Futures, "acct-a"),
                TotalMode::Auto
            ),
            member(
                "core-b",
                20.0,
                key(Brand::Bybit, MarketKind::Futures, "acct-b"),
                TotalMode::Auto
            ),
        ]),
        [10.0, 20.0]
    );
}

/// Breakage: `fold_accounts` treating two unknown accounts (`merge: None`) as equal — every core
/// without an identity would fold into one.
#[test]
fn cores_without_an_account_never_merge() {
    assert_eq!(
        totals(&[
            member("core-a", 10.0, None, TotalMode::Auto),
            member("core-b", 20.0, None, TotalMode::Auto),
        ]),
        [10.0, 20.0]
    );
}

/// Breakage: `fold_accounts` letting an `Exclude` core without identity fall into the solo arm —
/// the user's exclusion would be ignored for exactly the cores the setting exists for.
#[test]
fn an_excluded_core_is_left_out_even_without_an_account() {
    let out = fold_accounts(&[
        member("core-a", 10.0, None, TotalMode::Exclude),
        member("core-b", 20.0, None, TotalMode::Auto),
    ]);
    assert_eq!(out.rows.iter().map(|r| r.total).collect::<Vec<_>>(), [20.0]);
    assert_eq!(out.excluded_by_user, ["core-a"]);
}

/// Breakage: `fold_accounts` folding a `Separate` core into an `Auto` group on its key — the
/// user asked for that core to be counted on its own.
#[test]
fn a_separate_core_counts_beside_an_auto_core_on_its_account() {
    let k = key(Brand::Okx, MarketKind::Futures, "acct-a");
    let out = fold_accounts(&[
        member("core-a", 10.0, k.clone(), TotalMode::Auto),
        member("core-b", 20.0, k, TotalMode::Separate),
    ]);
    assert_eq!(
        out.rows.iter().map(|r| r.total).collect::<Vec<_>>(),
        [10.0, 20.0]
    );
    assert!(out.folded.is_empty());
}

/// Breakage: `fold_accounts` reporting a fold (or dropping the row) when no member of a group
/// has a usable figure — the total would stop saying the account is still missing.
#[test]
fn a_group_with_nothing_usable_keeps_its_first_row_and_reports_no_fold() {
    let k = key(Brand::Bybit, MarketKind::Futures, "acct-a");
    let mut a = member("core-a", 0.0, k.clone(), TotalMode::Auto);
    a.reading.figures.state = BalanceState::Awaiting;
    let mut b = member("core-b", 0.0, k, TotalMode::Auto);
    b.reading.figures.state = BalanceState::Awaiting;
    let out = fold_accounts(&[a, b]);
    assert_eq!(out.rows.len(), 1);
    assert_eq!(out.rows[0].state, BalanceState::Awaiting);
    assert!(out.folded.is_empty());
}

/// Breakage: Binance becoming a unified-wallet brand, or the futures kind dropping out of its
/// key — spot and futures are separate money on one uid, while two futures cores on it are one
/// wallet; Bitget spot and futures on one account share one wallet.
#[test]
fn binance_wallets_split_by_market_and_bitget_folds() {
    assert_eq!(
        totals(&[
            member(
                "core-a",
                10.0,
                binance(MarketKind::Spot, 777),
                TotalMode::Auto
            ),
            member(
                "core-b",
                20.0,
                binance(MarketKind::Futures, 777),
                TotalMode::Auto
            ),
        ]),
        [10.0, 20.0],
        "Binance spot and futures on one uid are both counted"
    );
    assert_eq!(
        totals(&[
            member(
                "core-a",
                20.0,
                binance(MarketKind::Futures, 777),
                TotalMode::Auto
            ),
            member(
                "core-b",
                20.0,
                binance(MarketKind::Futures, 777),
                TotalMode::Auto
            ),
        ]),
        [20.0],
        "two Binance futures cores on one uid count once"
    );
    assert_eq!(
        totals(&[
            member(
                "core-a",
                30.0,
                key(Brand::BitGet, MarketKind::Spot, "acct-a"),
                TotalMode::Auto
            ),
            member(
                "core-b",
                30.0,
                key(Brand::BitGet, MarketKind::Futures, "acct-a"),
                TotalMode::Auto
            ),
        ]),
        [30.0],
        "Bitget spot and futures on one account count once"
    );
}

/// Merge key of a core on `brand` stating `address` and a Binance uid field.
fn addressed(brand: Brand, address: &str, uid: i64) -> Option<AccountMergeKey> {
    merge_key(
        Some(Venue {
            brand,
            kind: MarketKind::Futures,
        }),
        AccountIdentity::from_auth("", address, uid),
    )
}

/// Breakage: `venue.rs::merge_key` keying Hyperliquid on the Binance uid field (a checksum of the
/// address there) — one wallet would be summed twice, or two wallets folded into one.
#[test]
fn hyperliquid_cores_fold_by_address_whatever_the_uid_field() {
    assert_eq!(
        totals(&[
            member(
                "core-a",
                10.0,
                addressed(Brand::Hyperliquid, "0xabc", 1),
                TotalMode::Auto
            ),
            member(
                "core-b",
                10.0,
                addressed(Brand::Hyperliquid, "0xabc", 2),
                TotalMode::Auto
            ),
        ]),
        [10.0],
        "one address counts once"
    );
    assert_eq!(
        totals(&[
            member(
                "core-a",
                10.0,
                addressed(Brand::Hyperliquid, "0xabc", 1),
                TotalMode::Auto
            ),
            member(
                "core-b",
                20.0,
                addressed(Brand::Hyperliquid, "0xdef", 1),
                TotalMode::Auto
            ),
        ]),
        [10.0, 20.0],
        "two addresses are two wallets"
    );
}

/// Breakage: Gate or HTX folding on their stated identity — it is not proof of one wallet, so
/// both cores must be counted.
#[test]
fn gate_and_htx_cores_on_one_identity_are_both_counted() {
    for brand in [Brand::Gate, Brand::Htx] {
        assert_eq!(
            totals(&[
                member(
                    "core-a",
                    10.0,
                    addressed(brand, "0xabc", 7),
                    TotalMode::Auto
                ),
                member(
                    "core-b",
                    20.0,
                    addressed(brand, "0xabc", 7),
                    TotalMode::Auto
                ),
            ]),
            [10.0, 20.0],
            "{brand:?}"
        );
    }
}

/// Breakage: `fold_accounts` naming every non-kept member as folded — a core with no data would
/// be reported as counted elsewhere though it contributed nothing.
#[test]
fn an_unusable_member_is_not_named_as_folded() {
    let k = key(Brand::Bybit, MarketKind::Futures, "acct-a");
    let mut waiting = member("core-c", 0.0, k.clone(), TotalMode::Auto);
    waiting.reading.figures.state = BalanceState::Awaiting;
    let out = fold_accounts(&[
        member("core-a", 10.0, k.clone(), TotalMode::Auto),
        waiting,
        member("core-b", 5.0, k.clone(), TotalMode::Auto),
    ]);
    assert_eq!(out.rows.iter().map(|r| r.total).collect::<Vec<_>>(), [10.0]);
    assert_eq!(out.folded.len(), 1);
    assert_eq!(out.folded[0].folded, ["core-b"]);

    let mut alone = member("core-c", 0.0, k.clone(), TotalMode::Auto);
    alone.reading.figures.state = BalanceState::Awaiting;
    let solo = fold_accounts(&[member("core-a", 10.0, k, TotalMode::Auto), alone]);
    assert!(solo.folded.is_empty(), "nothing usable was folded");
}

/// An `Auto` Binance futures core on uid 777 reporting `wallet` in `currency`.
fn futures(name: &str, total: f64, wallet: ReportedWallet, currency: &str) -> TotalMember {
    let mut m = member(
        name,
        total,
        binance(MarketKind::Futures, 777),
        TotalMode::Auto,
    );
    m.reading.wallet = wallet;
    m.reading.currency = currency.to_string();
    m
}

/// The same core with its last reading retained after the connection ended.
fn offline(mut m: TotalMember) -> TotalMember {
    m.reading.figures.state = BalanceState::Stale;
    m
}

/// Breakage: #1429 — folding a Single-Asset account by uid alone keeps the larger of the USDT and
/// the USDC wallet and drops the other from the total. Two cores on one currency are still one
/// wallet, and the fold names it.
#[test]
fn a_single_asset_account_counts_each_currency_once() {
    use ReportedWallet::Currency;
    let out = fold_accounts(&[
        futures("usdt-a", 100.0, Currency, "USDT"),
        futures("usdc", 40.0, Currency, "USDC"),
        futures("usdt-b", 100.0, Currency, "USDT"),
    ]);
    assert_eq!(
        out.rows.iter().map(|r| r.total).collect::<Vec<_>>(),
        [100.0, 40.0]
    );
    assert_eq!(out.folded.len(), 1);
    assert_eq!(out.folded[0].kept, "usdt-a");
    assert_eq!(out.folded[0].folded, ["usdt-b"]);
    assert_eq!(out.folded[0].currency.as_deref(), Some("USDT"));
}

/// Breakage: splitting a Multi-Assets account by currency (#1442) — both cores report the one
/// shared wallet, and the total would double it. An empty shared wallet is still that wallet.
#[test]
fn a_multi_assets_account_counts_once_across_currencies() {
    use ReportedWallet::SharedUsd;
    for total in [150.0, 0.0] {
        let out = fold_accounts(&[
            futures("usdt", total, SharedUsd, "USDT"),
            futures("usdc", total, SharedUsd, "USDC"),
        ]);
        assert_eq!(
            out.rows.iter().map(|r| r.total).collect::<Vec<_>>(),
            [total]
        );
        assert_eq!(out.folded[0].folded, ["usdc"]);
        assert_eq!(out.folded[0].currency, None);
    }
}

/// Breakage: an older core that reports no wallet counted beside its updated siblings, or its
/// trading credit chosen over the shared wallet for being larger. The mode is the account's, so
/// a silent core joins its currency's wallet in one mode and the shared wallet in the other.
#[test]
fn a_silent_core_follows_the_mode_its_siblings_report() {
    use ReportedWallet::{Currency, SharedUsd, Unknown};
    assert_eq!(
        totals(&[
            futures("old-usdt", 101.0, Unknown, "USDT"),
            futures("new-usdt", 100.0, Currency, "USDT"),
            futures("old-usdc", 40.0, Unknown, "USDC"),
        ]),
        [100.0, 40.0],
        "the reported USDT wallet, not the silent core's larger computation"
    );
    let shared = fold_accounts(&[
        futures("old-usdt", 900.0, Unknown, "USDT"),
        futures("new-usdc", 150.0, SharedUsd, "USDC"),
    ]);
    assert_eq!(
        shared.rows.iter().map(|r| r.total).collect::<Vec<_>>(),
        [150.0]
    );
    assert_eq!(shared.folded[0].kept, "new-usdc");
}

/// Breakage: inferring a mode where no core reports one — two silent cores keep today's single
/// contribution whatever their currencies and amounts.
#[test]
fn silent_cores_keep_one_contribution_per_account() {
    use ReportedWallet::Unknown;
    let out = fold_accounts(&[
        futures("usdt", 100.0, Unknown, "USDT"),
        offline(futures("usdc", 140.0, Unknown, "USDC")),
    ]);
    assert_eq!(
        out.rows.iter().map(|r| r.total).collect::<Vec<_>>(),
        [140.0],
        "the larger reading, stale or not"
    );
    assert_eq!(out.folded[0].currency, None);
}

/// Breakage: a core that is offline since before the account changed its mode deciding for the
/// live ones, or its old shared figure added to the wallets that replaced it.
#[test]
fn a_retained_report_of_an_earlier_mode_does_not_overrule_live_cores() {
    use ReportedWallet::{Currency, SharedUsd};
    // Multi-Assets then, Single-Asset now.
    let out = fold_accounts(&[
        offline(futures("off-usdc", 150.0, SharedUsd, "USDC")),
        futures("usdt", 100.0, Currency, "USDT"),
    ]);
    let counted: Vec<f64> = out
        .rows
        .iter()
        .filter(|r| r.usable())
        .map(|r| r.total)
        .collect();
    assert_eq!(counted, [100.0]);
    assert_eq!(
        out.rows[0].state,
        BalanceState::Awaiting,
        "the USDC wallet is not known yet, and the total says so"
    );
    // Single-Asset then, Multi-Assets now.
    assert_eq!(
        totals(&[
            offline(futures("off-usdc", 40.0, Currency, "USDC")),
            futures("usdt", 150.0, SharedUsd, "USDT"),
        ]),
        [150.0]
    );
}

/// Breakage: the largest-total rule applied to a reported wallet — the cores state one figure, so
/// a larger one retained from before a withdrawal is only older.
#[test]
fn a_live_reading_of_a_reported_wallet_beats_a_larger_retained_one() {
    use ReportedWallet::{Currency, SharedUsd};
    for wallet in [Currency, SharedUsd] {
        let out = fold_accounts(&[
            offline(futures("off", 500.0, wallet, "USDT")),
            futures("on", 100.0, wallet, "USDT"),
        ]);
        assert_eq!(
            (out.rows[0].total, out.rows[0].state),
            (100.0, BalanceState::Live)
        );
        assert_eq!(out.folded[0].kept, "on");
    }
}

/// Breakage: a core with no snapshot silently folded into a Single-Asset account — its wallet may
/// be the one missing from the total, which would then read as complete.
#[test]
fn a_core_of_unknown_currency_is_awaited_on_a_single_asset_account() {
    let mut silent = futures("new", 0.0, ReportedWallet::Unknown, "");
    silent.reading = AccountReading::default();
    let out = fold_accounts(&[
        futures("usdt", 100.0, ReportedWallet::Currency, "USDT"),
        silent,
    ]);
    assert_eq!(out.rows.len(), 2);
    assert_eq!(out.rows[1].state, BalanceState::Awaiting);
}

/// Breakage: the reported wallet overriding the user's own setting — a `Separate` core is counted
/// apart even on a shared wallet, and an `Exclude` one is out.
#[test]
fn the_core_setting_outranks_the_reported_wallet() {
    use ReportedWallet::SharedUsd;
    let mut apart = futures("apart", 150.0, SharedUsd, "USDC");
    apart.mode = TotalMode::Separate;
    let mut left_out = futures("out", 150.0, SharedUsd, "USDC");
    left_out.mode = TotalMode::Exclude;
    let out = fold_accounts(&[futures("usdt", 150.0, SharedUsd, "USDT"), apart, left_out]);
    assert_eq!(
        out.rows.iter().map(|r| r.total).collect::<Vec<_>>(),
        [150.0, 150.0]
    );
    assert_eq!(out.excluded_by_user, ["out"]);
}
