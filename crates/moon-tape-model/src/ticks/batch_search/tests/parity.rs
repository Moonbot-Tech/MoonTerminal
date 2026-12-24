//! One search whoever prices its points: with an engine that answers by the tape model itself,
//! the batched search gives the model search's own answer.

use super::*;
use crate::ticks::search::test_grids::legacy;

/// The tape model behind the engine's interface.
struct ModelEngine<'a> {
    kind: &'a str,
    defaults: &'a HashMap<String, f64>,
}

impl BatchScorer for ModelEngine<'_> {
    fn price(
        &self,
        deals: &[PreparedDeal],
        variants: &[Changes],
        _: &(dyn Fn() -> bool + Sync),
    ) -> Option<Vec<Vec<Results>>> {
        let one = |d: &PreparedDeal, changes: &Changes| {
            let mut values = (*d.own).clone();
            values.extend(changes.iter().cloned());
            let sv = StrategyValues {
                values: &values,
                defaults: self.defaults,
            };
            let model = ModelSettings::default();
            let entry = entry_params_for(self.kind, &sv, model);
            let exit = exit_params(&sv, model);
            let out = simulate(&d.deal, &d.ticks, &entry, &exit, d.entry_line.as_deref());
            vec![ReplayedDeal::of(d, &out)]
        };
        Some(
            deals
                .iter()
                .map(|d| variants.iter().map(|changes| one(d, changes)).collect())
                .collect(),
        )
    }
}

/// Deals with a spike under each entry and a wandering price after it.
fn market(n: i64, kind: &str) -> Vec<PreparedDeal> {
    let own = [
        ("MShotPrice", "1"),
        ("MShotPriceMin", "0.5"),
        ("SellPrice", "0.8"),
    ];
    let mut deals = sample(n, &own);
    for d in &mut deals {
        let uid = d.deal.report_uid;
        d.deal.kind = kind.into();
        d.deal.buy_set_ms = Some(d.deal.buy_ms - 5_000);
        d.trail_ms = 5_000;
        let (mut x, mut price) = (uid as u64 * 7_919 + 1, 100.0f64);
        let prints: Vec<(i64, f64)> = (0..600)
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                price *= 1.0 + ((x % 2_001) as f64 - 1_000.0) / 400_000.0;
                let spike = if (290..300).contains(&i) { 0.985 } else { 1.0 };
                (d.deal.buy_ms - 15_000 + i * 50, price * spike)
            })
            .collect();
        d.ticks = tape(&prints).into();
    }
    deals
}

/// Same answer, same candidate, same walks, over an exit search, an entry search and a search of
/// both groups nested, screened and not — priced in batches and in fewer variants.
#[test]
fn an_engine_of_the_tape_model_answers_as_the_model_does() {
    let cases: [(&str, &[&str], bool, bool); 4] = [
        (
            "PumpsDetection",
            &[
                "SellPrice",
                "StopLoss",
                "PriceDownTimer",
                "SellModifier",
                "Add1minDelta",
            ],
            false,
            false,
        ),
        (
            "MoonShot",
            &["MShotPrice", "MShotPriceMin", "MShotAdd1minDelta"],
            false,
            false,
        ),
        (
            "MoonShot",
            &["MShotAdd1minDelta", "SellPrice", "StopLoss"],
            true,
            false,
        ),
        (
            "MoonShot",
            &["MShotAdd1minDelta", "SellPrice", "StopLoss"],
            true,
            true,
        ),
    ];
    for (kind, keys, nest, screen) in cases {
        let deals = market(30, kind);
        let held = HashMap::new();
        // What the schema says of a field the strategies leave out: the engine is not asked for a
        // term at zero, which the model knows to be the strategies as they stand.
        let defaults = [("mshotadd1mindelta".to_string(), 0.0)].into();
        let fields: Vec<&'static TickParam> = TICK_PARAMS
            .iter()
            .filter(|f| f.kinds.is_empty() || f.kinds.contains(&kind))
            .filter(|f| !f.not_kinds.contains(&kind))
            .collect();
        let locked: HashSet<String> = TICK_PARAMS
            .iter()
            .map(|f| f.key.to_string())
            .filter(|key| !keys.contains(&key.as_str()))
            .collect();
        let params = || SearchParams {
            held: &held,
            defaults: &defaults,
            kind,
            vary_entry: kind == "MoonShot",
            vary_exit: true,
            locked: &locked,
            grids: legacy(),
            restarts: 3,
            min_n: Some(3),
            seed: Some(11),
            train_frac: 0.7,
            max_passes: 16,
            model: ModelSettings::default(),
            keep_corridor: true,
            risk: RiskLimits::default(),
            screen_entry: screen,
        };
        let model = suggest_with_candidate(&deals, &params(), &SearchHandle::new());
        let engine = ModelEngine {
            kind,
            defaults: &defaults,
        };
        let got = suggest_batched(
            &deals,
            &BatchSearch {
                params: params(),
                fields: &fields,
                nest,
                scorer: &engine,
            },
            &SearchHandle::new(),
        );
        let ours = answer(&got);
        let theirs = model.result.as_ref().expect("the model's answer");
        let text = |r: &SearchResult| {
            let mut r = r.clone();
            // The entry fills an engine has none of, and end points told apart by what is sent.
            (r.stats.fills_reused, r.stats.distinct) = (0, 0);
            format!("{r:?}")
        };
        assert_eq!(text(ours), text(theirs), "{kind} {keys:?} {nest} {screen}");
        assert_eq!(
            format!("{:?} {:?}", got.suggested.candidate, got.suggested.searched),
            format!("{:?} {:?}", model.candidate, model.searched)
        );
        let asked = ours.stats.evaluations;
        eprintln!(
            "{kind} nest {nest} screen {screen}: {asked} requests, {:?}",
            got.work
        );
        assert!(got.work.variants <= asked);
        assert!(got.work.batches * 4 < asked, "{:?} for {asked}", got.work);
    }
}
