use super::*;

/// The same variant is the same text, a changed field is written once, and a threshold goes into
/// the strategy's own formula.
#[test]
fn a_variant_is_the_strategy_with_its_fields_replaced() {
    let own: HashMap<String, String> = [
        ("SignalType", "Spread"),
        ("sellprice", "1.5"),
        ("UseStopLoss", "NO"),
        ("MaxOrders", "3"),
        ("Comment", ""),
        ("SellByCustomEMA", "EMA(30s,1s) > 2.5"),
    ]
    .map(|(key, value)| (key.into(), value.into()))
    .into();
    let changes = [
        ("SellPrice", "2"),
        ("UseStopLoss", "YES"),
        ("MaxOrders", "2.0"),
        ("SellByCustomEMA#1", "3"),
    ]
    .map(|(key, value)| (key.to_owned(), value.to_owned()));
    let formula = fold_formula_edits(&own, &changes).pop().unwrap().1;
    assert_ne!(formula, own["SellByCustomEMA"]);
    let want = format!(
        "##Begin_Strategy\r\n   Active=-1\r\n   FVersion=12\r\n  MaxOrders=2\r\n  SellByCustomEMA={formula}\r\n  \
         SellPrice=2\r\n  SignalType=Spread\r\n  UseStopLoss=YES\r\n##End_Strategy\r\n"
    );
    assert_eq!(variant(&own, &changes), Ok(Variant::text(want, Vec::new())));
    assert_eq!(variant(&HashMap::new(), &changes), Err(Missing::Settings));
}
