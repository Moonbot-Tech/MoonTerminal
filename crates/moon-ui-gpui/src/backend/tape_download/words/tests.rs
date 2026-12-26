use std::sync::Arc;

use moon_core::db::backtest_downloads::Order;
use moon_core::market::cut::Conditions;
use moon_core::market::tape_download::{Coin, CoinState, Flowing, JobView, Snapshot, Stage, Why};

use super::bar;

fn job(stage: Stage, done: f32, is_under_way: bool) -> Arc<JobView> {
    Arc::new(JobView {
        id: 1,
        set: 1,
        order: Order {
            exchange: "4:00000000".into(),
            from_ms: 0,
            to_ms: 1,
            conditions: Conditions::default(),
        },
        stage,
        done,
        flowing: is_under_way.then(Flowing::default),
        coins: vec![Coin {
            market: "ACEUSDT".into(),
            state: CoinState::Reading(0.5),
        }],
    })
}

fn told(jobs: &[Arc<JobView>]) -> Option<(String, bool)> {
    let snapshot = Snapshot {
        jobs: jobs.to_vec(),
        unread: None,
    };
    bar(&snapshot).map(|bar| (bar.text, bar.is_halted))
}

/// The bar shows the job under way and one the terminal had to pause; what the user paused and what
/// an earlier run has left is no news there.
#[test]
fn only_what_moves_or_got_stuck_is_shown() {
    let _locale = crate::test_locale::force("en");
    let resting = [
        job(Stage::Paused(None), 0.4, false),
        job(Stage::Stopped, 0.4, false),
        job(Stage::Done, 1.0, false),
        job(Stage::Queued, 0.0, false),
    ];
    assert_eq!(told(&resting), None);
    let reading = job(Stage::Reading, 0.378, true);
    assert_eq!(told(&[reading]), Some(("Tapes 37%".into(), false)));
    let last_steps = job(Stage::Candles, 1.0, true);
    assert_eq!(told(&[last_steps]), Some(("Tapes 99%".into(), false)));
    let offline = job(Stage::Offline("host: no line".into()), 0.4, true);
    assert_eq!(
        told(&[offline]),
        Some(("Tapes: no connection".into(), false))
    );
    let why = Why::NoRoom {
        needs: 2 << 30,
        room: 1 << 20,
    };
    let stuck = job(Stage::Paused(Some(why)), 0.4, false);
    assert_eq!(told(&[stuck]), Some(("Tapes: paused".into(), true)));
}
