//! Binance USD-M account totals: moonproto balances through the feed snapshot, the core store and
//! the fold, to the figure the Assets footer and the Telegram Mini App both print.

use moonproto::state::{BalancesState, MarketsState};
use moonproto::{AccountTotals, ExchangeCode, ServerInfo};

use super::super::{balance_identity, build_assets};
use crate::account::AccountIdentity;
use crate::config::{AppConfig, ServerConfig, TotalMode};
use crate::feed::{AccountWallet, AssetsSnapshot, ConnStatus, FeedMsg};
use crate::session::balances::{AccountAggregate, aggregate_account_figures};
use crate::session::{BalanceState, SessionManager};

/// What the feed publishes for a core on uid 777: `(free, full)` trading funds plus `scope`.
fn published(
    code: ExchangeCode,
    base: &str,
    (free, full): (f64, f64),
    scope: AccountTotals,
) -> AssetsSnapshot {
    let mut balances = BalancesState::new();
    balances.global.btc_balance_total = free;
    balances.global.btc_balance_full = full;
    balances.account_totals = scope;
    let info = ServerInfo {
        exchange_code: Some(code),
        base_currency_name: Some(base.into()),
        ..Default::default()
    };
    build_assets(
        &MarketsState::new(),
        Default::default(),
        Some(&balances),
        &info,
        AccountIdentity::from_auth("", "", 777),
    )
}

/// The Multi-Assets scope with these USD amounts.
fn shared(available_usd: f64, wallet_usd: f64) -> AccountTotals {
    AccountTotals::SharedUsd {
        available_usd,
        wallet_usd,
    }
}

/// A session whose stores hold `cores`, ids from 1. No core has a connection, as after its session
/// ended: the exchange and the account are known from the retained snapshots alone.
fn session(cores: &[(ConnStatus, AssetsSnapshot)]) -> SessionManager {
    let mut session = SessionManager::start(&AppConfig::headless(Vec::new()), 0.0, None, None);
    for (id, (status, assets)) in (1u64..).zip(cores) {
        session.store_mut().ensure(id);
        let core = session.store_mut().core_mut(id).expect("just ensured");
        core.apply(FeedMsg::Status(status.clone()));
        core.apply(FeedMsg::Assets(assets.clone()));
    }
    session
}

/// The account total over every core of `session`, folded the way both surfaces fold it.
fn total(session: &SessionManager, cores: u64, servers: &[ServerConfig]) -> AccountAggregate {
    let rows: Vec<_> = (1..=cores)
        .map(|id| {
            let core = session.store().core(id).expect("seeded core");
            (id, format!("core-{id}"), core.account_reading())
        })
        .collect();
    aggregate_account_figures(session, servers, &rows)
}

/// Sum of `cores`, all of them live.
fn live_total(cores: &[AssetsSnapshot]) -> (Option<f64>, Option<f64>) {
    let cores: Vec<_> = cores
        .iter()
        .map(|assets| (ConnStatus::Ready, assets.clone()))
        .collect();
    let sum = total(&session(&cores), cores.len() as u64, &[]).sum;
    (sum.free, sum.total)
}

/// Breakage: #1429 — any link dropping the reported scope makes a USDT and a USDC core of one
/// account count as one wallet, or doubles the one wallet of a Multi-Assets account.
#[test]
fn one_account_is_two_wallets_in_single_asset_and_one_in_multi_assets() {
    let f = ExchangeCode::FBinance;
    let single = [
        published(f, "USDT", (60.0, 100.0), AccountTotals::Currency),
        published(f, "USDC", (30.0, 40.0), AccountTotals::Currency),
        published(f, "USDT", (60.0, 100.0), AccountTotals::Currency),
    ];
    assert_eq!(live_total(&single), (Some(90.0), Some(140.0)));

    let multi = [
        published(f, "USDT", (6.0, 6.0), shared(8.0, 10.0)),
        published(f, "USDC", (6.0, 6.0), shared(8.0, 10.0)),
    ];
    assert_eq!(live_total(&multi), (Some(8.0), Some(10.0)));

    let silent = [
        published(f, "USDT", (60.0, 100.0), AccountTotals::Unknown),
        published(f, "USDC", (30.0, 40.0), AccountTotals::Unknown),
    ];
    assert_eq!(live_total(&silent), (Some(60.0), Some(100.0)));
}

/// Breakage: a reported zero wallet replaced by the available amount. The older fallback for a
/// venue that omits the full balance still serves the core's own row.
#[test]
fn a_reported_zero_wallet_stays_zero() {
    let f = ExchangeCode::FBinance;
    assert_eq!(
        live_total(&[published(f, "USDT", (5.0, 0.0), AccountTotals::Currency)]),
        (Some(5.0), Some(0.0))
    );
    assert_eq!(
        live_total(&[published(f, "USDT", (6.0, 6.0), shared(3.0, 0.0))]),
        (Some(3.0), Some(0.0))
    );
}

/// Breakage: the account wallet written over the trading fields — the header and order sizing
/// would then size orders by money the core cannot trade with.
#[test]
fn the_trading_balance_is_the_same_whatever_the_account_reports() {
    for scope in [
        AccountTotals::Unknown,
        AccountTotals::Currency,
        shared(8.0, 10.0),
    ] {
        let global = published(ExchangeCode::FBinance, "USDT", (5.0, 6.0), scope).global;
        assert_eq!((global.btc_total, global.btc_full), (5.0, 6.0));
        assert_eq!((global.free_usdt, global.total_usdt), (5.0, 6.0));
        assert!(global.usd_rate_known);
    }
}

/// Breakage: the base currency's rate deciding the shared pair, which is already in USD. A core
/// trading in a currency with no rate still counts its shared wallet, unscaled; a Single-Asset
/// wallet in that currency has no value and is reported unpriced rather than as zero.
#[test]
fn only_a_currency_wallet_needs_the_base_rate() {
    let f = ExchangeCode::FBinance;
    let priced = [(
        ConnStatus::Ready,
        published(f, "BNFCR", (6.0, 6.0), shared(8.0, 10.0)),
    )];
    let with_rate = session(&priced);
    assert_eq!(
        with_rate.store().core(1).unwrap().balance_state(),
        BalanceState::Unpriced,
        "the core's own balance has no rate"
    );
    assert_eq!(total(&with_rate, 1, &[]).sum.total, Some(10.0));

    let unpriced = [(
        ConnStatus::Ready,
        published(f, "BNFCR", (6.0, 6.0), AccountTotals::Currency),
    )];
    let sum = total(&session(&unpriced), 1, &[]).sum;
    assert_eq!((sum.total, sum.unpriced), (None, 1));

    let corrupt = [(
        ConnStatus::Ready,
        published(f, "USDT", (6.0, 6.0), shared(f64::NAN, 10.0)),
    )];
    let sum = total(&session(&corrupt), 1, &[]).sum;
    assert_eq!((sum.total, sum.unpriced), (None, 1));
}

/// Breakage: the scope read on a spot or COIN-M core — their wallets are other money of the uid
/// and stay beside the futures wallet.
#[test]
fn spot_and_coin_m_wallets_stay_beside_the_shared_one() {
    for code in [ExchangeCode::Binance, ExchangeCode::QBinance] {
        let other = published(code, "USDT", (20.0, 20.0), shared(8.0, 10.0));
        assert_eq!(other.global.wallet, AccountWallet::Unknown, "{code:?}");
        let futures = published(
            ExchangeCode::FBinance,
            "USDT",
            (6.0, 6.0),
            shared(8.0, 10.0),
        );
        assert_eq!(
            live_total(&[futures, other]),
            (Some(28.0), Some(30.0)),
            "{code:?}"
        );
    }
}

/// Breakage: a retained snapshot losing its account or its scope when the connection ends — an
/// offline core would count the wallet its live sibling already counts, or drop its own.
#[test]
fn a_retained_snapshot_folds_like_a_live_one() {
    let f = ExchangeCode::FBinance;
    let multi = session(&[
        (
            ConnStatus::Ready,
            published(f, "USDT", (6.0, 6.0), shared(8.0, 10.0)),
        ),
        (
            ConnStatus::Disconnected,
            published(f, "USDC", (6.0, 6.0), shared(9.0, 12.0)),
        ),
    ]);
    let aggregate = total(&multi, 2, &[]);
    assert_eq!(
        (aggregate.sum.total, aggregate.sum.stale),
        (Some(10.0), 0),
        "the live reading of the shared wallet"
    );
    assert_eq!(aggregate.folded[0].folded, ["core-2"]);

    let single = session(&[
        (
            ConnStatus::Ready,
            published(f, "USDT", (60.0, 100.0), AccountTotals::Currency),
        ),
        (
            ConnStatus::Disconnected,
            published(f, "USDC", (30.0, 40.0), AccountTotals::Currency),
        ),
    ]);
    let sum = total(&single, 2, &[]).sum;
    assert_eq!((sum.total, sum.stale), (Some(140.0), 1));
}

/// Breakage: the user's setting ignored for a core that reports its wallet.
#[test]
fn the_core_setting_still_decides() {
    let f = ExchangeCode::FBinance;
    let cores = session(&[
        (
            ConnStatus::Ready,
            published(f, "USDT", (6.0, 6.0), shared(8.0, 10.0)),
        ),
        (
            ConnStatus::Ready,
            published(f, "USDC", (6.0, 6.0), shared(8.0, 10.0)),
        ),
    ]);
    let second = |total_mode| {
        let mut server: ServerConfig = serde_json::from_str(r#"{"id":2,"name":"core-2"}"#).unwrap();
        server.total_mode = total_mode;
        total(&cores, 2, &[server]).sum.total
    };
    assert_eq!(second(TotalMode::Auto), Some(10.0));
    assert_eq!(second(TotalMode::Separate), Some(20.0));
    assert_eq!(second(TotalMode::Exclude), Some(10.0));
}

/// Breakage: the Assets redraw signature hashing the core's own trust state alone — this core is
/// unpriced before and after the disconnect, and the footer would keep its wallet as current.
#[test]
fn the_account_state_goes_stale_while_the_own_balance_stays_unpriced() {
    let assets = published(
        ExchangeCode::FBinance,
        "BNFCR",
        (6.0, 6.0),
        shared(8.0, 10.0),
    );
    let mut session = session(&[(ConnStatus::Ready, assets)]);
    let core = session.store_mut().core_mut(1).unwrap();
    assert_eq!(core.account_state(), BalanceState::Live);
    core.apply(FeedMsg::Status(ConnStatus::Disconnected));
    assert_eq!(core.balance_state(), BalanceState::Unpriced);
    assert_eq!(core.account_state(), BalanceState::Stale);
}

/// Breakage: a silent core's available funds, printed for the full balance it omits, outranking
/// the zero its sibling reports for the very wallet.
#[test]
fn a_reported_zero_outranks_a_silent_cores_available_funds() {
    let f = ExchangeCode::FBinance;
    assert_eq!(
        live_total(&[
            published(f, "USDT", (5.0, 0.0), AccountTotals::Unknown),
            published(f, "USDT", (5.0, 0.0), AccountTotals::Currency),
        ]),
        (Some(5.0), Some(0.0))
    );
}

/// An `AuthCheck` answer naming `binance_account_id` and `account_id`.
fn auth(binance_account_id: i64, account_id: &str) -> moonproto::AuthCheckResponse {
    moonproto::AuthCheckResponse {
        binance_account_id,
        btc_address: String::new(),
        spot_ref: 0,
        is_sub_account: false,
        account_id: account_id.to_string(),
        recvd_max_payload: None,
        known_dexes: Vec::new(),
        hl_dex_market: None,
        hl_spot_market: None,
        binance_portfolio_margin: None,
    }
}

/// Breakage: a balance published while a restarted core has not confirmed its identity yet losing
/// its account — it would replace the retained snapshot and count the shared wallet twice, for
/// good if the connection ended before `AuthCheck` came back.
#[test]
fn a_core_confirming_its_identity_again_still_folds() {
    let f = ExchangeCode::FBinance;
    let sibling = published(f, "USDC", (6.0, 6.0), shared(8.0, 10.0));
    let mut last = None;
    let mut publish = |auth: Option<&moonproto::AuthCheckResponse>| {
        let identity = balance_identity(auth, &mut last);
        let mut assets = published(f, "USDT", (6.0, 6.0), shared(8.0, 10.0));
        assets.account = crate::venue::merge_key(crate::venue::venue(f.stable_id()), identity);
        assets
    };
    let ours = auth(777, "");
    for current in [Some(&ours), None, None] {
        assert_eq!(
            live_total(&[publish(current), sibling.clone()]).1,
            Some(10.0),
            "auth stated: {}",
            current.is_some()
        );
    }
    // The core came back on another account: other money.
    assert_eq!(
        live_total(&[publish(Some(&auth(778, ""))), sibling]).1,
        Some(20.0)
    );
}

/// Breakage: the remembered account outliving an answer that names none — a core now on such an
/// account would fold its balance into the wallets of the previous one.
#[test]
fn a_remembered_account_ends_with_the_next_answer() {
    let mut last = None;
    assert!(balance_identity(Some(&auth(777, "")), &mut last).is_some());
    assert_eq!(balance_identity(Some(&auth(0, "")), &mut last), None);
    assert_eq!(balance_identity(None, &mut last), None);
}
