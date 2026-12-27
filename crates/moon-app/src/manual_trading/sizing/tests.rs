//! Synthetic collateral sizing regressions shared by manual orders and FireTest quote overrides.

use super::{ManualOrderRefusal, ManualTrading};
use moon_core::market::{MarketQuantityUnit, OrderSizeRules};

#[test]
fn a_manual_order_uses_live_strategy_fields_and_only_explicit_stop_overrides() {
    use super::super::state::tests::{CORE, GROUP, Host, MARKET};
    use super::super::types::{HOOK_STRATEGY_KIND, MANUAL_STRATEGY_KIND};
    use moon_core::feed::{ClientSettingsEdit as Edit, StrategyRow};
    use moon_core_settings::{SharedConfig, core_config_from_proto};

    let mut host = Host::new(false, false);
    let store = host.session.store_mut();
    store.ensure(CORE);
    let data = store.core_mut(CORE).unwrap();
    data.schema = Some(Default::default());
    let mut config = core_config_from_proto(&SharedConfig::default());
    config.manual.ignore_strat_sell_price = true;
    data.core_config = Some(config);
    let manual = StrategyRow {
        id: 11,
        name: "Manual".into(),
        kind: "Manual".into(),
        kind_ordinal: MANUAL_STRATEGY_KIND,
        fields: vec![
            ("SellPrice".into(), "0.5".into()),
            ("StopLoss".into(), "3".into()),
            ("UseStopLoss".into(), "Yes".into()),
        ],
        folder_path: String::new(),
        last_edit_ms: 0,
        active: Some(true),
        checked: true,
        is_short: false,
    };
    data.strategies = vec![
        manual.clone(),
        StrategyRow {
            id: 22,
            name: "Hook".into(),
            kind_ordinal: HOOK_STRATEGY_KIND,
            fields: vec![("StopLoss".into(), "7".into())],
            ..manual
        },
    ];
    let edit = |host: &mut Host, edit| {
        host.edit().edit_group_exit(GROUP, Some(CORE), edit);
    };
    let overlay = |host: &mut Host| host.edit().view().manual_exit_overlay(CORE).unwrap();
    let order = |host: &mut Host| {
        host.edit()
            .view()
            .resolve_manual_order_terms(CORE, MARKET, 100., false, Some(1.))
            .unwrap()
    };
    let expect_queue = |host: &mut Host, expected| {
        let exit = order(host).exit;
        let _ = host
            .edit()
            .queue_visible_stop(CORE, MARKET, 100., false, exit);
        assert_eq!(!host.edit().state.pending_stops.is_empty(), expected);
        host.edit().state.pending_stops.clear();
    };
    edit(&mut host, Edit::SetFixedSellPct { slot: 3, pct: 1.5 });
    edit(&mut host, Edit::SelectFixedSellSlot(3));
    host.edit().set_manual_strat(CORE, true, 11);
    host.edit().set_ms_mb_logic(CORE, false);

    assert_eq!(
        order(&mut host).planned_sell,
        super::planned_sell_price(100., 1.5, false)
    );
    assert_eq!(overlay(&mut host).stop_pct, -3.);
    let data = host.session.store_mut().core_mut(CORE).unwrap();
    data.strategies[0].fields[1].1 = "-25".into();
    assert_eq!(overlay(&mut host).stop_pct, -25.);
    expect_queue(&mut host, false);
    edit(&mut host, Edit::StopLossPct(-2.));
    expect_queue(&mut host, true);
    let data = host.session.store_mut().core_mut(CORE).unwrap();
    data.strategies[0].fields[1].1 = "5".into();
    data.strategies[0].fields[2].1 = "No".into();
    assert_eq!(overlay(&mut host).stop_pct, -2.);
    assert!(!overlay(&mut host).stop_on);
    edit(&mut host, Edit::EngageMainTakeProfit);
    edit(&mut host, Edit::ScalpTakeProfit(0.56));
    assert_eq!(
        order(&mut host).planned_sell,
        super::planned_sell_price(100., 0.56, false)
    );

    let data = host.session.store_mut().core_mut(CORE).unwrap();
    data.core_config
        .as_mut()
        .unwrap()
        .manual
        .ignore_strat_sell_price = false;
    data.strategies[0].fields[0].1 = "1.8".into();
    edit(&mut host, Edit::SelectFixedSellSlot(3));
    assert_eq!(order(&mut host).planned_sell, None);
    assert_eq!(order(&mut host).exit.fixed_sell_slot, None);
    assert_eq!(overlay(&mut host).take_profit_pct, Some(1.8));

    let data = host.session.store_mut().core_mut(CORE).unwrap();
    data.strategies[0]
        .fields
        .push(("UseHookStrategy".into(), "Hook".into()));
    assert_eq!(overlay(&mut host).stop_pct, -7.);
    assert_eq!(overlay(&mut host).take_profit_pct, None);
    let data = host.session.store_mut().core_mut(CORE).unwrap();
    data.strategies[1]
        .fields
        .push(("HookPriceDistance".into(), "0".into()));
    assert_eq!(overlay(&mut host).source, 11);
    assert_eq!(overlay(&mut host).take_profit_pct, Some(1.8));
    assert_eq!(overlay(&mut host).stop_pct, -2.);
    edit(&mut host, Edit::PanicIfPriceDrop(true));
    expect_queue(&mut host, true);
    let data = host.session.store_mut().core_mut(CORE).unwrap();
    data.strategies[1].fields.last_mut().unwrap().1 = "25".into();
    assert_eq!(overlay(&mut host).source, 22);
    expect_queue(&mut host, false);
    let data = host.session.store_mut().core_mut(CORE).unwrap();
    data.strategies[1].fields.pop();
    use moon_core::feed::{SchemaField, SchemaFieldUi, SchemaKind, SchemaSection};
    data.schema.as_mut().unwrap().kinds.push(SchemaKind {
        ordinal: HOOK_STRATEGY_KIND,
        name: "MoonHook".into(),
        sections: vec![SchemaSection {
            title: "Hook".into(),
            fields: vec![SchemaField {
                name: "HookPriceDistance".into(),
                type_name: "Int32".into(),
                ui: SchemaFieldUi::Edit,
                picklist: vec![],
                default: Some("0".into()),
            }],
        }],
    });
    assert_eq!(overlay(&mut host).source, 11);
    let data = host.session.store_mut().core_mut(CORE).unwrap();
    data.strategies[0].fields.last_mut().unwrap().1 = "Missing".into();
    expect_queue(&mut host, false);
    let data = host.session.store_mut().core_mut(CORE).unwrap();
    data.strategies[0].fields.pop();
    data.schema = None;
    expect_queue(&mut host, false);
}

/// Dividing a linear quote amount by the token price oversizes the core's money amount.
#[test]
fn linear_quote_size_stays_in_account_collateral() {
    let rules = OrderSizeRules {
        unit: MarketQuantityUnit::Coins,
        min_order_usd: Some(4.0),
    };
    assert_eq!(
        ManualTrading::manual_order_collateral_size(1, "XALPHA_UNIT", 12.0, 0.08, rules, || Some(
            1.0
        )),
        Ok(12.0)
    );
    // A non-dollar account still buys the requested USD equivalent, as manual presets did.
    assert_eq!(
        ManualTrading::manual_order_collateral_size(1, "XALPHA_UNIT", 12.0, 0.08, rules, || Some(
            2.0
        )),
        Ok(6.0)
    );
}

/// Treating inverse collateral as quote money or contracts spends the wrong coin amount.
#[test]
fn inverse_quote_size_uses_coin_collateral_without_contract_multiplier() {
    let rules = OrderSizeRules {
        unit: MarketQuantityUnit::Contracts(25.0),
        min_order_usd: Some(4.0),
    };
    assert_eq!(
        ManualTrading::manual_order_collateral_size(1, "XALPHA_UNIT", 12.0, 80.0, rules, || {
            panic!("inverse collateral must not query the account USD rate")
        }),
        Ok(0.15)
    );
}

/// Bypassing the shared floor lets quote overrides queue orders the venue cannot accept.
#[test]
fn quote_size_refuses_below_minimum_in_both_collateral_units() {
    for unit in [
        MarketQuantityUnit::Coins,
        MarketQuantityUnit::Contracts(25.0),
    ] {
        let rules = OrderSizeRules {
            unit,
            min_order_usd: Some(4.0),
        };
        assert_eq!(
            ManualTrading::manual_order_collateral_size(1, "XALPHA_UNIT", 3.0, 80.0, rules, || {
                Some(1.0)
            }),
            Err(ManualOrderRefusal::BelowMinimum {
                usd: 3.0,
                minimum: 4.0
            })
        );
        let expected = match unit {
            MarketQuantityUnit::Coins => 4.0,
            MarketQuantityUnit::Contracts(_) => 0.05,
        };
        assert_eq!(
            ManualTrading::manual_order_collateral_size(1, "XALPHA_UNIT", 4.0, 80.0, rules, || {
                Some(1.0)
            }),
            Ok(expected)
        );
    }
}

/// Removing validation sends non-finite/zero amounts, or guesses a missing collateral rate.
#[test]
fn quote_size_requires_valid_amount_and_collateral_rate() {
    for unit in [
        MarketQuantityUnit::Coins,
        MarketQuantityUnit::Contracts(25.0),
    ] {
        let rules = OrderSizeRules {
            unit,
            min_order_usd: None,
        };
        for usd in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                ManualTrading::manual_order_collateral_size(
                    1,
                    "XALPHA_UNIT",
                    usd,
                    80.0,
                    rules,
                    || Some(1.0)
                ),
                Err(ManualOrderRefusal::MissingSize)
            );
        }
        let (price, rate) = match unit {
            MarketQuantityUnit::Coins => (80.0, None),
            MarketQuantityUnit::Contracts(_) => (0.0, Some(1.0)),
        };
        assert_eq!(
            ManualTrading::manual_order_collateral_size(
                1,
                "XALPHA_UNIT",
                12.0,
                price,
                rules,
                || rate
            ),
            Err(ManualOrderRefusal::NoRate)
        );
    }
}
