//! An engine whose variants differ by luck alone: how often the search calls it an improvement,
//! by itself, by the holdout, and by the checks beside them.

use super::*;
use crate::ticks::search::MIN_HOLDOUT;

/// A number in -1..1 fixed by the deal and the variant.
fn luck(deal: &PreparedDeal, v: &Values, seed: u64) -> f64 {
    let mut keys: Vec<_> = v.iter().filter(|(k, _)| k.starts_with("Toy")).collect();
    keys.sort();
    let text = format!("{seed} {} {keys:?}", deal.deal.report_uid);
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    let mixed = (hash ^ (hash >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    ((mixed >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
}

/// On pure noise the fitted slice improves every time; the held-back one, which the search never
/// saw, stops about half of it, and the two checks most of the rest.
#[test]
fn noise_improves_the_fit_and_not_the_holdout() {
    const SEEDS: u64 = 200;
    let grid = steps(15);
    let deals = sample(60, &[("ToyA", "3"), ("ToyB", "3"), ("ToyC", "3")]);
    let (mut fitted, mut held, mut checked) = (0, 0, 0);
    for seed in 0..SEEDS {
        let mut setup = Setup::numbers(&[("ToyA", &grid), ("ToyB", &grid), ("ToyC", &grid)]);
        setup.seed = seed + 1;
        setup.restarts = 3;
        let price = |deal: &PreparedDeal, v: &Values| made(deal, luck(deal, v, seed));
        let got = setup.run(&deals, &Toy::new(&price));
        let found = answer(&got);
        let base = found.base_train.as_ref().expect("the base trades all");
        if found.train.profit <= base.profit {
            continue;
        }
        fitted += 1;
        let (hold, hold_base) = (
            found.holdout.as_ref().expect("a holdout"),
            found.base_holdout.as_ref().expect("its base"),
        );
        if hold.n < MIN_HOLDOUT || hold.profit <= hold_base.profit {
            continue;
        }
        held += 1;
        let checks = got.checks.as_ref().expect("checks");
        // As the axis reads them: the gain without its best deal on both slices, and every value
        // beside the answer no worse than the strategies on the held-back deals.
        let steady = checks.neighbours.iter().all(|beside| {
            [&beside.below, &beside.above].into_iter().all(|step| {
                step.as_ref()
                    .and_then(|step| step.holdout.as_ref())
                    .is_some_and(|score| score.tally.profit >= hold_base.profit)
            })
        });
        let survives = checks.whole().survives() && checks.holdout.is_some_and(|g| g.survives());
        if survives && steady {
            checked += 1;
        }
    }
    eprintln!(
        "noise, {SEEDS} runs: fit improves {fitted}, holdout agrees {held}, checks agree {checked}"
    );
    assert!(fitted > SEEDS * 95 / 100, "{fitted}");
    assert!(held < SEEDS * 65 / 100, "{held}");
    assert!(checked < SEEDS * 20 / 100, "{checked}");
}
