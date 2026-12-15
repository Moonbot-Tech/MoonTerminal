//! What a refresh asks about, what it drops, and what it must leave alone.

use std::collections::HashMap;

use moon_core::feed::{ConnStatus, EngineActionKind, EngineActionResult, FeedMsg};
use moon_core::session::CoreStore;
use moon_core::session::store::StrategiesRefreshBlock as Block;

use super::{RefreshDrop, RefreshLoss, RefreshPlan};
use crate::strategies::{FieldEditKey, Key};

/// A store with connected cores 1 and 2, each with a refresh under way.
fn refreshing_store() -> CoreStore {
    let mut store = CoreStore::default();
    for core in [1, 2] {
        store.ensure(core);
        let data = store.core_mut(core).expect("core");
        data.apply(FeedMsg::Status(ConnStatus::Ready));
        data.strategies_refreshing = true;
    }
    store
}

/// The answer to a refresh.
fn answer(success: bool) -> FeedMsg {
    FeedMsg::EngineActions(vec![EngineActionResult {
        kind: EngineActionKind::RequestStrategiesSnapshot,
        success,
        error_code: 0,
        error_msg: String::new(),
    }])
}

fn draft(core: u64, id: u64, field: &str) -> FieldEditKey {
    (core, id, field.to_string())
}

/// Only the addressed core's own work is counted, once per strategy; none of it means no question.
///
/// Mutation: count fields instead of strategies, or every core's drafts, and the confirmation
/// names a loss that will not happen; drop the pending edits, and they vanish unannounced.
#[test]
fn the_question_is_asked_only_for_unsaved_work_on_the_addressed_cores() {
    let drafts = HashMap::from([
        (draft(1, 7, "OrderSize"), "5".to_string()),
        (draft(1, 7, "TakeProfit"), "2".to_string()),
        (draft(2, 8, "OrderSize"), "9".to_string()),
    ]);
    let staged: HashMap<Key, bool> = HashMap::from([((1, 8), true), ((2, 7), false)]);
    let open = |core| if core == 1 { 3 } else { 0 };

    let loss = RefreshLoss::capture(&[1], &drafts, &staged, open);
    assert_eq!((loss.drafts, loss.checks, loss.sent), (1, 1, 3));
    assert!(!loss.is_empty());
    let both = RefreshLoss::capture(&[1, 2], &drafts, &staged, open);
    assert_eq!((both.drafts, both.checks, both.sent), (2, 2, 3));
    assert!(RefreshLoss::capture(&[3], &drafts, &staged, open).is_empty());
    for (drafts, staged, sent) in [(1, 0, 0), (0, 1, 0), (0, 0, 1)] {
        let loss = RefreshLoss {
            drafts,
            checks: staged,
            sent,
        };
        assert!(!loss.is_empty());
        assert_eq!(loss.lines().len(), 1);
    }
}

/// A selection of several cores asks the ones it can, and an old core is never among them.
#[test]
fn a_core_that_cannot_be_asked_is_left_out_with_its_reason() {
    let _locale = crate::test_locale::force("en");
    let block = |core| match core {
        2 => Some(Block::OldBuild),
        3 => Some(Block::Running),
        _ => None,
    };
    let mixed = RefreshPlan::capture(&[1, 2, 3, 4], block);
    assert_eq!(mixed.ready, vec![1, 4]);
    assert_eq!(mixed.hint().as_deref(), Some("unavailable: 2"));

    let old = RefreshPlan::capture(&[2], block);
    assert!(old.ready.is_empty());
    assert_eq!(old.hint().as_deref(), Some("needs MoonBot 7.72 L7"));
    assert_eq!(RefreshPlan::capture(&[1], block).hint(), None);
}

/// Drafts go only with the core's list, only for that core, and only as the trader last saw them
/// in the confirmation.
///
/// Mutation: drop them when the request leaves, and a lost reply costs the trader the edit while
/// the list stays old.
#[test]
fn drafts_go_only_once_the_core_s_list_has_arrived() {
    let drafts = HashMap::from([
        (draft(1, 7, "OrderSize"), "5".to_string()),
        (draft(1, 8, "OrderSize"), "6".to_string()),
        (draft(2, 7, "OrderSize"), "9".to_string()),
    ]);
    let staged: HashMap<Key, bool> = HashMap::from([((1, 8), true), ((2, 7), true)]);
    let capture = |core| RefreshDrop::capture(core, 0, &drafts, &staged);

    let mut store = refreshing_store();
    let (mut now, mut checks) = (drafts.clone(), staged.clone());
    let mut drops = vec![capture(1), capture(2)];
    assert!(RefreshDrop::settle(&mut drops, &store, &mut now, &mut checks).is_empty());
    assert_eq!(drops.len(), 2, "both answers are still awaited");

    // The trader goes on typing while the answer is on its way.
    now.insert(draft(1, 8, "OrderSize"), "60".to_string());
    store.core_mut(1).expect("core").apply(answer(true));
    store.core_mut(2).expect("core").apply(answer(false));
    assert_eq!(
        RefreshDrop::settle(&mut drops, &store, &mut now, &mut checks)
            .into_iter()
            .map(|(core, _)| core)
            .collect::<Vec<_>>(),
        vec![1],
        "a failed refresh adopts nothing"
    );
    assert!(drops.is_empty());
    assert_eq!(
        now,
        HashMap::from([
            (draft(1, 8, "OrderSize"), "60".to_string()),
            (draft(2, 7, "OrderSize"), "9".to_string()),
        ])
    );
    assert_eq!(checks, HashMap::from([((2, 7), true)]));
}
