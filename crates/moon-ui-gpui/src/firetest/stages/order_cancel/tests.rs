//! Cancellation selection against synthetic rows. No client or live order is involved.

use super::test_buy;
use crate::test_support::fixtures::order_row;

#[test]
fn a_similar_order_cannot_stand_in_for_the_test_buy() {
    let mut own = order_row(41, &[]);
    own.status = "BuySet".into();
    own.fill_pct = 0.0;
    own.filled = false;
    own.buy_price = 98.0;
    let market = own.market.clone();
    let mut other = own.clone();
    other.uid = 99;
    other.target = 99u64.into();
    other.buy_price = 99.0;
    let mut rows = vec![other];
    assert_eq!(test_buy(&rows, 42, &market), Ok(None));
    rows.push(own.clone());
    assert_eq!(test_buy(&rows, 42, &market).unwrap().unwrap().uid(), 42);
    assert!(test_buy(&rows, 42, "OTHER").is_err());
    rows[1].status = "SellSet".into();
    assert!(test_buy(&rows, 42, &market).is_err());
    rows[1] = own.clone();
    rows[1].fill_pct = 25.0;
    assert!(test_buy(&rows, 42, &market).is_err());
    rows[1] = own.clone();
    rows.push(own);
    assert!(test_buy(&rows, 42, &market).is_err());
}

#[test]
fn changing_main_stops_the_test() {
    use super::same_main;
    assert!(same_main(Some((7, "X".into())), 7, "X"));
    assert!(!same_main(Some((8, "X".into())), 7, "X"));
    assert!(!same_main(Some((7, "Y".into())), 7, "X"));
    assert!(!same_main(None, 7, "X"));
}
