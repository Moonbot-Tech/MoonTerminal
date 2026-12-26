use std::sync::Arc;

use moon_core::db::backtest_downloads::Order;
use moon_core::market::cut::Conditions;
use moon_core::market::tape_download::{Flowing, JobView, Snapshot, Stage};

use super::{in_order, waiting};

fn job(id: i64, stage: Stage) -> Arc<JobView> {
    let is_going = matches!(stage, Stage::Reading);
    Arc::new(JobView {
        id,
        set: id,
        order: Order {
            exchange: "4:00000000".into(),
            from_ms: 0,
            to_ms: 1,
            conditions: Conditions::default(),
        },
        stage,
        done: 0.0,
        flowing: is_going.then(Flowing::default),
        coins: Vec::new(),
    })
}

/// The one under way stands first and the line after it in the order it will go; of what is over the
/// newest is looked for.
#[test]
fn the_line_keeps_its_order_and_the_newest_is_first_of_the_rest() {
    let snapshot = Snapshot {
        jobs: vec![
            job(1, Stage::Done),
            job(2, Stage::Paused(None)),
            job(3, Stage::Reading),
            job(4, Stage::Queued),
            job(5, Stage::Stopped),
            job(6, Stage::Queued),
            job(7, Stage::Paused(None)),
        ],
        unread: None,
    };
    let order: Vec<i64> = in_order(&snapshot).iter().map(|job| job.id).collect();
    assert_eq!(order, [3, 4, 6, 7, 2, 5, 1]);
    assert_eq!(waiting(&snapshot), 5);
}
