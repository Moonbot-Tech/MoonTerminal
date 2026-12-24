use super::*;
use moon_tape_model::tape::Side;

/// Prints of these quantities at one price.
fn prints(price: f32, quantities: &[f32]) -> Vec<Tick> {
    quantities
        .iter()
        .enumerate()
        .map(|(i, &qty)| Tick {
            time_ms: i as f64,
            price,
            qty,
            side: Side::Buy,
        })
        .collect()
}

/// `to_coins` over these quantities: whether it read them, and what it left.
fn read(source: TileSource, value: TickValue, price: f32, quantities: &[f32]) -> (bool, Vec<f32>) {
    let mut ticks = prints(price, quantities);
    let sized = to_coins(&mut ticks, source, value);
    (sized, ticks.iter().map(|t| t.qty).collect())
}

/// A contract of so many coins, ordered by the whole contract.
fn linear(coins_per_contract: f64) -> TickValue {
    TickValue::LinearContracts {
        coins_per_contract,
        step: coins_per_contract,
    }
}

const COIN_M: TickValue = TickValue::InverseContracts {
    usd_per_contract: 10.0,
};

/// Multiplying a core's coins by the contract's size is what made the volume of a saved OKX, Gate
/// or COIN-M trade wrong by that size.
#[test]
fn a_cores_prints_are_coins_whatever_a_contract_is_worth() {
    for value in [linear(100.0), COIN_M, TickValue::Unknown] {
        assert_eq!(
            read(TileSource::Core, value, 2.0, &[300.0, 4.0]),
            (true, vec![300.0, 4.0])
        );
    }
}

#[test]
fn a_public_routes_contracts_become_coins_or_stay_unsized() {
    let venue = TileSource::Venue;
    assert_eq!(read(venue, linear(100.0), 2.0, &[3.0]), (true, vec![300.0]));
    // Three contracts of ten dollars at two dollars a coin.
    assert_eq!(read(venue, COIN_M, 2.0, &[3.0]), (true, vec![15.0]));
    assert_eq!(read(venue, TickValue::Base, 2.0, &[3.0]), (true, vec![3.0]));
    assert_eq!(
        read(venue, TickValue::Unknown, 2.0, &[3.0]),
        (false, vec![3.0])
    );
    // A quiet stretch holds nothing to misread.
    assert_eq!(read(venue, TickValue::Unknown, 2.0, &[]), (true, vec![]));
}

/// What a station sent without naming its source is told by the lot the quantities are whole
/// numbers of, and by nothing when they fit both.
#[test]
fn an_unnamed_stations_prints_are_told_by_their_lot() {
    let station = TileSource::Station;
    let tenths = [4.0, 17.0, 200.0, 3.0, 51.0];
    // A contract of 0.1 coin: a coin quantity has tenths, a count of contracts has none.
    assert_eq!(
        read(station, linear(0.1), 2.0, &[4.0, 1.7]),
        (true, vec![4.0, 1.7])
    );
    assert_eq!(
        read(station, linear(0.1), 2.0, &tenths),
        (true, vec![0.4, 1.7, 20.0, 0.3, 5.1])
    );
    assert_eq!(
        read(station, linear(0.1), 2.0, &tenths[..2]),
        (false, tenths[..2].to_vec())
    );
    // A contract of 100 coins: coins come in hundreds, contracts do not.
    assert_eq!(
        read(station, linear(100.0), 2.0, &[500.0, 7.0]),
        (true, vec![50_000.0, 700.0])
    );
    let hundreds = [500.0, 700.0, 100.0, 1_200.0, 300.0];
    assert_eq!(
        read(station, linear(100.0), 2.0, &hundreds),
        (true, hundreds.to_vec())
    );
    // Recorded while the contract was ten coins: whole tens are no count of contracts.
    let tens = [50.0, 170.0, 120.0, 2_030.0, 10.0];
    assert_eq!(
        read(station, linear(100.0), 2.0, &tens),
        (true, tens.to_vec())
    );
}

/// A thousandth of a contract off is off. Ten contracts at 0.999 a coin, read as coins, are worth
/// 0.999 of a contract: taken for a whole one, they left a FIL span of the archive without a size.
#[test]
fn a_near_miss_is_not_a_whole_contract() {
    let (sized, coins) = read(TileSource::Station, COIN_M, 0.999, &[10.0, 10.0]);
    assert!(sized);
    assert!(
        coins.iter().all(|qty| (qty - 100.1).abs() < 0.01),
        "{coins:?}"
    );
}

/// Coins far below one contract are no count of contracts, however close to zero contracts they are.
#[test]
fn dust_is_not_a_whole_number_of_contracts() {
    let value = TickValue::LinearContracts {
        coins_per_contract: 0.0001,
        step: 0.0001,
    };
    let dust = [0.0001, 0.0002, 0.0009, 0.0003, 0.0005];
    assert_eq!(
        read(TileSource::Station, value, 90_000.0, &dust),
        (true, dust.to_vec())
    );
}

/// Where a tenth of a contract can be ordered, whole contracts are still contracts, and quantities
/// that are whole in both lots tell nothing.
#[test]
fn whole_contracts_of_a_divisible_contract_are_not_coins() {
    let tenths = |coins_per_contract: f64| TickValue::LinearContracts {
        coins_per_contract,
        step: coins_per_contract / 10.0,
    };
    let whole = [3.0, 1.0, 7.0, 2.0, 5.0];
    assert_eq!(
        read(TileSource::Station, tenths(1_000.0), 2.0, &whole),
        (true, vec![3_000.0, 1_000.0, 7_000.0, 2_000.0, 5_000.0])
    );
    assert_eq!(
        read(TileSource::Station, tenths(10.0), 2.0, &whole),
        (false, whole.to_vec())
    );
}

/// The lot is the market's own, not one contract: OKX trades hundredths of a BTC contract.
#[test]
fn a_fractional_contract_lot_is_not_taken_for_coins() {
    let btc = TickValue::LinearContracts {
        coins_per_contract: 0.01,
        step: 0.0001,
    };
    let contracts = [0.05, 1.25, 3.0, 0.11, 0.4];
    let (sized, coins) = read(TileSource::Station, btc, 90_000.0, &contracts);
    assert!(sized);
    assert!((coins[1] - 0.0125).abs() < 1e-7, "{coins:?}");
    let coins = [0.0005, 0.0125, 0.03, 0.0011, 0.004];
    assert_eq!(
        read(TileSource::Station, btc, 90_000.0, &coins),
        (true, coins.to_vec())
    );
    let no_lot = TickValue::LinearContracts {
        coins_per_contract: 0.01,
        step: 0.0,
    };
    assert!(!read(TileSource::Station, no_lot, 90_000.0, &contracts).0);
}

#[test]
fn an_unnamed_stations_coin_margined_prints_are_told_by_their_worth() {
    let station = TileSource::Station;
    // At 3 001.5 a contract of ten dollars is 0.00333 of the coin.
    assert_eq!(
        read(station, COIN_M, 3_001.5, &[0.01, 0.02]),
        (true, vec![0.01, 0.02])
    );
    let (sized, coins) = read(station, COIN_M, 3_001.5, &[7.0]);
    assert!(sized);
    assert!((coins[0] - 70.0 / 3_001.5).abs() < 1e-7);
    // Both readings are whole at a price of ten.
    assert!(!read(station, COIN_M, 10.0, &[7.0, 0.0]).0);
}

#[test]
fn the_lot_is_one_every_print_is_whole_in() {
    let lot = |quantities: &[f32]| lot_of(quantities.iter().map(|&qty| f64::from(qty)));
    let near = |step: Option<f64>, want: f64| (step.unwrap() / want - 1.0).abs() < 1e-9;
    assert!(near(lot(&[4_200.0, 12_066.0, 39_612.0]), 1.0));
    assert!(near(lot(&[0.3, 0.7, 1_234.5]), 0.1));
    assert!(near(lot(&[300.0, 1_100.0]), 100.0));
    assert!(near(lot(&[0.0, 0.012]), 0.001));
    // A hundredth of a step off is off.
    assert!(near(lot(&[1_000.0, 2_010.0, 5_000.0]), 10.0));
    assert_eq!(lot(&[0.0]), None);
}

/// What was written out as a file is in coins, whatever a contract is worth.
#[test]
fn a_files_prints_are_coins() {
    assert_eq!(
        read(TileSource::File, linear(100.0), 2.0, &[3.0]),
        (true, vec![3.0])
    );
}

/// A coin Gate no longer lists is in no core's catalogue: its own coins tell the contract, and its
/// contracts are then read by it.
#[test]
fn a_gone_coins_own_tapes_tell_its_contract() {
    use TileSource::{Core, Station, Venue};
    let coins = prints(2.0, &[300.0, 700.0, 100.0, 1_200.0, 5_000.0]);
    let contracts = prints(2.0, &[3.0, 40.0, 1.0, 12.0, 7.0]);
    let round = prints(2.0, &[30.0, 40.0, 10.0, 10.0, 70.0]);
    let tenths = prints(2.0, &[0.3, 4.0, 0.1, 1.2, 0.7]);
    let worth = worth_by_tapes([(Station, &coins[..]), (Station, &contracts[..])]);
    assert_eq!(worth, linear(100.0));
    assert_eq!(
        read(Station, worth, 2.0, &[3.0, 40.0]),
        (true, vec![300.0, 4_000.0])
    );
    // Contracts by their source, round as they may be, have no vote, and a core's coins outvote.
    assert_eq!(
        worth_by_tapes([(Venue, &round[..]), (Station, &coins[..])]),
        linear(100.0)
    );
    assert_eq!(
        worth_by_tapes([(Core, &tenths[..]), (Station, &round[..])]),
        linear(0.1)
    );
    // A core's coins whole in ones alone: a contract is a coin.
    assert_eq!(worth_by_tapes([(Core, &contracts[..])]), TickValue::Base);
    // Contracts alone or too few coins tell nothing, and two sizes tell of a change.
    for spans in [
        vec![(Station, &contracts[..]), (Station, &coins[..3])],
        vec![(Venue, &round[..])],
        vec![(Station, &coins[..]), (Station, &round[..])],
    ] {
        assert_eq!(worth_by_tapes(spans), TickValue::Unknown);
    }
    assert!(tapes_tell("9:00000000") && !tapes_tell("15:00000000"));
}

/// A part of a span reads as the whole does: cut to its round prints alone it would turn into coins.
#[test]
fn a_cut_span_keeps_its_unit() {
    let span = prints(2.0, &[3.0, 20.0, 10.0]);
    let (part, sized) = part_in_coins(&span, TileSource::Station, linear(100.0), (1, 2));
    assert!(sized);
    assert_eq!(
        part.iter().map(|t| t.qty).collect::<Vec<_>>(),
        [2_000.0, 1_000.0]
    );
}

/// An exchange that counts coins needs no core to say so, and only there.
#[test]
fn a_coin_counting_exchange_needs_no_core() {
    assert_eq!(worth_on("4:00000000", TickValue::Unknown), TickValue::Base);
    assert_eq!(
        worth_on("221:00000000", TickValue::Unknown),
        TickValue::Base
    );
    assert_eq!(
        worth_on("15:00000000", TickValue::Unknown),
        TickValue::Unknown
    );
    assert_eq!(worth_on("15:00000000", linear(10.0)), linear(10.0));
}
