use moon_backtest::tuner::tapes::Tested;
use moon_core::db::tuner::ticks::params::ParamSection;

use super::super::state::settings_sig;
use super::*;
use crate::analytics::tuner::ticks::sections::GridRow;

fn values(of: &[(&str, &str)]) -> Values {
    let of = of
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()));
    of.collect()
}

fn play(strategy_id: i64, own: &[(&str, &str)]) -> Play {
    let tested = Arc::new(Tested {
        kind: "MoonShot".into(),
        own: Arc::new(values(own)),
    });
    Play {
        strategy_id,
        core_uid: 7,
        kind: 6,
        exchange: None,
        sig: settings_sig(&tested),
        tested,
    }
}

/// The model's own fields and a list, in an order that is not the model's.
fn grid() -> Vec<GridSection> {
    let knob = |key: &str| {
        let param = TICK_PARAMS.iter().find(|param| param.key == key);
        GridRow {
            scalar: true,
            key: key.to_string(),
            role: RowRole::Knob(param.expect("a field of the model")),
        }
    };
    let list = GridRow {
        scalar: false,
        key: "CoinsBlackList".to_string(),
        role: RowRole::Fixed,
    };
    vec![GridSection {
        section: ParamSection::Filters,
        rows: vec![
            list,
            knob("StopLoss"),
            knob("MShotSellAtLastPrice"),
            knob("MShotPriceMin"),
            knob("MShotPrice"),
        ],
    }]
}

/// What most of the trades were made with is laid beside today's settings, what places the entry
/// first; the same number spelled otherwise, a number or a switch left out at its default, is no
/// difference.
///
/// Mutation: compare the spellings, and every strategy is told to have changed.
#[test]
fn the_settings_of_the_trades_are_laid_beside_todays() {
    let old = values(&[
        ("MShotPrice", "1.7"),
        ("MShotPriceMin", "1.23"),
        ("StopLoss", "-1.0"),
        ("CoinsBlackList", "A,B"),
    ]);
    let odd = values(&[("MShotPrice", "9"), ("MShotPriceMin", "1.23")]);
    let trades = [(1, &old), (1, &odd), (1, &old), (2, &odd)];
    let mut was = Was::of(trades.map(|(id, of)| ((id, 7), of)).into_iter());
    let today = [
        ("MShotPrice", "2.5"),
        ("MShotPriceMin", "1.5"),
        ("StopLoss", "-1"),
        ("CoinsBlackList", "A"),
        ("MShotSellAtLastPrice", "NO"),
    ];
    let same = [
        ("MShotPrice", "9.0"),
        ("MShotPriceMin", "1.23"),
        ("StopLoss", "-2"),
    ];
    let plays = [play(2, &same), play(1, &today)];
    was.beside(
        &plays,
        &grid(),
        &HashMap::from([
            ("stoploss".to_string(), -2.0),
            ("mshotsellatlastprice".to_string(), 0.0),
        ]),
    );
    let told: Vec<_> = (was.moved.iter())
        .flat_map(|(of, fields)| fields.iter().map(|field| (of.0, field)))
        .map(|(id, of)| (id, of.key.as_str(), of.was.as_str(), of.now.as_str()))
        .collect();
    assert_eq!(
        told,
        [
            (1, "MShotPrice", "1.7", "2.5"),
            (1, "MShotPriceMin", "1.23", "1.5"),
            (1, "CoinsBlackList", "A,B", "A"),
        ]
    );
}
