use std::collections::BTreeMap;
use std::sync::Arc;

use moon_core::market::tape_weights::{Figures, Snapshot, Weight, Work};

use super::delete;

const GB: i64 = 1 << 30;

fn asked(weight: Weight, gives_back: bool) -> String {
    let figures = Figures {
        gives_back,
        collections: BTreeMap::from([(7, weight)]),
        ..Figures::default()
    };
    let now = Snapshot {
        figures: Some(Arc::new(figures)),
        work: Work::None,
        failed: None,
    };
    delete(7, |id| (id != 9).then(|| format!("set {id}")), &now)
}

/// The question tells what goes, and what stays and for whom; the two are all there is of the set.
///
/// Mutation: tell the weight for what is freed, and 5 GB are promised where 3 come back.
#[test]
fn the_question_before_a_deleting_tells_what_goes_and_what_stays() {
    let _locale = crate::test_locale::force("en");
    let weight = Weight {
        bytes: 5 * GB,
        freed: 3 * GB,
        trades: GB / 2,
        // One of another set by an edge of nothing, and one that is there no more.
        shared: BTreeMap::from([(1, GB), (2, 0), (9, GB)]),
    };
    let text = asked(weight.clone(), true);
    for told in ["3.00 GB", "2.00 GB", "your trades, “set 1”"] {
        assert!(text.contains(told), "{told} is not in: {text}");
    }
    assert!(!text.contains("5.00 GB") && !text.contains("set 2"));
    // The file that does not get shorter yet is told of only where something is promised.
    let later = asked(weight, false);
    assert!(later.len() > text.len());
    let nothing = Weight {
        bytes: GB,
        trades: GB,
        ..Weight::default()
    };
    assert_eq!(asked(nothing.clone(), false), asked(nothing, true));
}
