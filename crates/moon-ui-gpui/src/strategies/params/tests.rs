//! Strategy field labels and privacy decisions.

use super::field_keys;
use crate::strategies::private_strategy_number;

/// A name can resemble a private amount but measure a market price, count or percentage.
#[test]
fn strategy_numbers_cover_account_amounts_and_unknown_units() {
    for (name, private) in [
        ("OrderSize", true),
        ("OrderSizeStep", true),
        ("MinReducedSize", true),
        ("SellQuantity", true),
        ("MinFreeBalance", true),
        ("MaxBalance", true),
        ("MaxPosition", true),
        ("WatchMinPosition", true),
        ("TotalLoss", true),
        ("SessionProfitMin", true),
        ("SessionProfitMax", true),
        ("SessionStratMin", true),
        ("SessionStratMax", true),
        ("FilterMin", true),
        ("FilterMax", true),
        ("Amount", true),
        ("UnknownNumericField", true),
        ("MaxVolumeExtra", true),
        ("WorkingPriceMin", false),
        ("WorkingPriceMax", false),
        ("MShotPrice", false),
        ("BuyPriceStep", false),
        ("PriceStepMin", false),
        ("PriceStepMax", false),
        ("MaxVolume", false),
        ("MinHourlyVolume", false),
        ("MMOrderMin", false),
        ("MMOrderMax", false),
        ("MMOrderStep", false),
        ("WatchMinVolume", false),
        ("StopLoss", false),
        ("TakeProfit", false),
        ("SessionStratReduceMin", false),
        ("SessionStratIncreaseMax", false),
        ("SessionIncreaseOrderMax", false),
        ("SessionReduceOrderMin", false),
        ("SessionPlusCount", false),
        ("MaxActiveOrders", false),
        ("SessionPenaltyTime", false),
        ("BuyOrderReduce", false),
        ("TriggerKeyProfit", false),
        ("TriggerKeyLoss", false),
        ("MaxLeverage", false),
        ("BV_SV_FilterRatio", false),
    ] {
        for spelling in [
            name.to_owned(),
            name.to_ascii_lowercase(),
            name.to_ascii_uppercase(),
        ] {
            assert_eq!(private_strategy_number(&spelling), private, "{spelling}");
        }
    }
}

/// `params.rs::field_keys`: dropping an exact arm or weakening its case-sensitive guard
/// would make a known field fall back to its raw identifier or accept a schema spelling we do not
/// localize, leaving traders with an untranslated label or an invented match.
#[test]
fn field_labels_are_exact_and_fail_closed() {
    assert_eq!(
        field_keys("AutoBuy"),
        Some((Some("strat.field.AutoBuy"), Some("strat.label.AutoBuy")))
    );
    assert_eq!(field_keys("autobuy"), None);
    assert_eq!(
        field_keys("SilentNoCharts"),
        Some((None, Some("strat.label.SilentNoCharts")))
    );
    assert_eq!(field_keys("silentnocharts"), None);
}
