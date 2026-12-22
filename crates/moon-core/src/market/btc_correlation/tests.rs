use super::*;

/// Prices from 100 on, each `steps` percent from the last one, a bar apart.
fn path(steps: impl IntoIterator<Item = f64>) -> BTreeMap<i64, f64> {
    let mut price = 100.0;
    let mut prices = BTreeMap::from([(0, price)]);
    for (bar, step) in steps.into_iter().enumerate() {
        price *= (step / 100.0_f64).exp();
        prices.insert((bar as i64 + 1) * KIND_5M_MS, price);
    }
    prices
}

/// Moves with no pattern the test relies on, the same in every run.
fn wander(count: usize) -> Vec<f64> {
    let mut state = 7_u64;
    (0..count)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as f64 / f64::from(1_u32 << 31) - 0.5
        })
        .collect()
}

fn percent(coin: &BTreeMap<i64, f64>, btc: &BTreeMap<i64, f64>) -> Option<f64> {
    correlation(coin, btc).map(|r| (r * 100.0).round())
}

/// The number against one worked out by hand: moves of 1, 2, 3, 4 beside moves of 2, 1, 4, 3, over and
/// over, are 3 of 5 parts together. How much a coin moves is no part of it, nor is its drift.
///
/// Breakage: correlating prices instead of moves — two coins that both rose all day read as one.
#[test]
fn the_correlation_is_of_the_moves() {
    let four = |moves: [f64; 4]| path(moves.into_iter().cycle().take(80));
    assert_eq!(
        percent(&four([1.0, 2.0, 3.0, 4.0]), &four([2.0, 1.0, 4.0, 3.0])),
        Some(60.0)
    );
    let btc = wander(100);
    let coin = |by: f64| path(btc.iter().map(move |step| step * by + 0.2));
    assert_eq!(percent(&coin(5.0), &path(btc.clone())), Some(100.0));
    assert_eq!(percent(&coin(-0.5), &path(btc.clone())), Some(-100.0));
}

/// Forty-eight moves in common are the least, and a price that stood still has no correlation, which
/// is not a correlation of zero.
#[test]
fn too_little_and_nothing_moving_are_no_answer() {
    let btc = path(wander(300));
    assert!(percent(&path(wander(48)), &btc).is_some());
    assert_eq!(percent(&path(wander(47)), &btc), None);
    assert_eq!(percent(&path([0.0; 100]), &btc), None);
    assert_eq!(percent(&BTreeMap::new(), &btc), None);
}

/// The bars of the two are not cut at the same moments. One price seen through bars two minutes apart
/// is still one price, though neither has a bar where the other does.
///
/// Breakage: pairing the bars by the five minutes of the clock they are filed under. The same walk then
/// reads as 70 % linked to itself, and less the later in the day.
#[test]
fn bars_cut_at_other_moments_are_compared_at_the_same_ones() {
    // A price per minute, and bars of five of them, cut at the minute `from`.
    let mut price = 100.0;
    let minutes: Vec<f64> = wander(1_400)
        .into_iter()
        .map(|step| {
            price *= (step / 100.0).exp();
            price
        })
        .collect();
    let bars = |from: usize| -> BTreeMap<i64, f64> {
        (from + 5..minutes.len())
            .step_by(5)
            .map(|end| {
                let bar = &minutes[end - 5..end];
                (end as i64 * 60_000, bar.iter().sum::<f64>() / 5.0)
            })
            .collect()
    };
    let linked = percent(&bars(2), &bars(0)).expect("a day of moves");
    assert!((85.0..100.0).contains(&linked), "{linked}");
}

/// A stretch one of the two has no bars for gives no move, neither over it nor out of it: what is
/// left is compared bar for bar.
///
/// Breakage: pairing the two by their place in the list — after the first bar one of them lacks, every
/// later move stands beside another five minutes'.
#[test]
fn a_gap_is_left_out_and_shifts_nothing() {
    let steps = wander(200);
    let btc = path(steps.clone());
    let mut coin = btc.clone();
    coin.retain(|closed_ms, _| !(50..60).contains(&(closed_ms / KIND_5M_MS)));
    // The coin came back at another price: one move of it would outweigh all the others.
    for (_, price) in coin.range_mut(60 * KIND_5M_MS..) {
        *price *= 3.0;
    }
    assert_eq!(percent(&coin, &btc), Some(100.0));
}
