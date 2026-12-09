//! Regression tests for plain report-money aggregates.

use super::*;

/// The conversion resolver must not carry a private, incomplete copy of the quote universe.
///
/// Breakage: omitting a newly persisted ordinal from `QuoteCurrency::all`. The user-visible
/// consequence is that a valid two-leg historical route can never be discovered for that quote.
#[test]
fn ordered_quote_iterator_covers_every_persisted_identity() {
    let currencies = QuoteCurrency::all().collect::<Vec<_>>();
    assert_eq!(currencies.len(), 21);
    assert_eq!(currencies.first().copied(), Some(QuoteCurrency::btc()));
    assert_eq!(currencies.get(1).copied(), Some(QuoteCurrency::usdt()));
    assert_eq!(
        currencies.last().map(|currency| currency.ordinal()),
        Some(20)
    );
    assert!(
        currencies
            .windows(2)
            .all(|pair| pair[0].ordinal() + 1 == pair[1].ordinal())
    );
}

/// Plausible regression: removing the currency key from `QuoteBreakdown::from_groups` must fail
/// the bucket assertions, otherwise USDT and USDC are silently added into one false total.
#[test]
fn breakdown_merges_only_identical_known_quotes() {
    let totals = QuoteBreakdown::from_groups([
        (Some(1), 10.0, 2),
        (Some(8), 3.0, 1),
        (Some(1), -2.0, 1),
        (None, 9_999.0, 4),
        (Some(26), 8_888.0, 5),
    ]);

    assert_eq!(totals.orders, 13);
    assert_eq!(totals.unknown_orders, 9);
    assert_eq!(totals.totals.len(), 2);
    assert_eq!(totals.totals[0].currency.ticker(), "USDT");
    assert_eq!(totals.totals[0].profit, 8.0);
    assert_eq!(totals.totals[0].orders, 3);
    assert_eq!(totals.totals[1].currency.ticker(), "USDC");
    assert_eq!(totals.totals[1].profit, 3.0);
    assert_eq!(totals.scope(), QuoteScope::Unknown);
    assert_eq!(totals.traded_volume, TradedVolume::default());
}

/// `quote.rs::QuoteBreakdown::average_order_return` must gate an unknown scope on the PROFIT
/// buckets, not on the counted-spend buckets. Replacing `self.totals` with
/// `self.entry_spend.totals` would publish a USDT percentage while the Report head also contains
/// USDC profit, silently putting incomparable currencies on one footer line.
#[test]
fn unknown_scope_refuses_a_ratio_when_profit_and_counted_buckets_differ() {
    let totals =
        QuoteBreakdown::from_groups([(Some(1), 100.0, 1), (Some(8), 50.0, 1), (None, 0.0, 1)])
            .with_entry_spend(EntrySpend::from_groups([(
                Some(1),
                1,
                1_000.0,
                100.0,
                0,
                0.0,
                0.0,
            )]));

    assert_eq!(totals.scope(), QuoteScope::Unknown);
    assert_eq!(totals.entry_spend.totals.len(), 1);
    assert!(
        totals.average_order_return().is_none(),
        "two head-profit currencies cannot truthfully wear the one counted USDT denominator"
    );
}

/// `quote.rs::usable_average` must retain its `is_finite()` leg. Reducing it to `avg_order >
/// 0.0` would turn an infinite replica spend into a confident finite +0.0% footer percentage.
#[test]
fn average_order_return_rejects_an_infinite_average() {
    let totals = QuoteBreakdown::from_groups([(Some(1), 100.0, 1)]).with_entry_spend(
        EntrySpend::from_groups([(Some(1), 1, f64::INFINITY, 100.0, 0, 0.0, 0.0)]),
    );

    assert!(
        totals.average_order_return().is_none(),
        "an infinite average is not a meaningful denominator even when its resulting percentage is finite"
    );
}

/// `quote.rs::EntrySpend::unified` must require every counted row to have a valuation. Dropping
/// `valued_orders == counted_orders` would publish a partial USDT average as a complete one.
#[test]
fn unified_entry_spend_refuses_a_partially_valued_scope() {
    let spend = EntrySpend::from_groups([
        (Some(1), 1, 100.0, 10.0, 1, 100.0, 10.0),
        (Some(8), 1, 200.0, 20.0, 0, 0.0, 0.0),
    ]);

    assert_eq!(spend.counted_orders, 2);
    assert_eq!(spend.valued_orders, 1);
    assert_eq!(
        spend.unified(),
        None,
        "the independently seeded USDC row has no rate, so no complete unified denominator exists"
    );
}

/// Merging physical sources must keep each quote's reconstruction count beside its own subtotal.
/// Collapsing that pair back into an optional amount blanks the USDT bucket over one unprovable
/// row; reusing profit coverage instead would suppress the complete USDC bucket in this fixture.
#[test]
fn traded_volume_merges_quotes_and_keeps_each_bucket_reconstruction_count() {
    let volume = TradedVolume::from_groups([
        (Some(1), 2, 2, 420.0, 2, 840.0),
        (Some(1), 1, 0, 0.0, 0, 0.0),
        (Some(8), 1, 1, 75.0, 1, 75.0),
        (None, 2, 0, 0.0, 0, 0.0),
        // A source group with no eligible closed trade must not create a zero-valued bucket.
        (Some(0), 0, 0, 0.0, 0, 0.0),
    ]);

    assert_eq!(volume.eligible_orders, 6);
    assert_eq!(volume.reconstructed_orders, 3);
    assert_eq!(volume.valued_orders, 3);
    assert_eq!(volume.unknown_orders, 2);
    assert_eq!(volume.scope(), QuoteScope::Unknown);
    assert_eq!(volume.totals.len(), 2);
    assert_eq!(volume.totals[0].currency.ticker(), "USDT");
    assert_eq!(volume.totals[0].orders, 3);
    assert_eq!(
        volume.totals[0].reconstructed, 2,
        "the unprovable row shortens the USDT bucket instead of erasing it"
    );
    assert_eq!(volume.totals[0].amount, 420.0);
    assert_eq!(volume.totals[1].currency.ticker(), "USDC");
    assert_eq!(volume.totals[1].orders, 1);
    assert_eq!(volume.totals[1].reconstructed, 1);
    assert_eq!(volume.totals[1].amount, 75.0);
    assert_eq!(
        volume.usdt, None,
        "the unified figure stays complete-only whatever the native buckets publish"
    );
}
