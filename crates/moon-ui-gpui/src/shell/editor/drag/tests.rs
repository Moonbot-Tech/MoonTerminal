//! Refusal caching at the pointer sampling boundary.

use super::{BlockDrag, Bounds, EditOp, Point, Refusal, Side, Source, Target};

/// A move over the same location must not keep simulating an invisible landing.
#[test]
fn same_place_is_cached_until_the_operation_changes() {
    let source = Source::Existing("Orders".into());
    let mut drag = BlockDrag::new(source.clone(), Point::default(), 170.);
    let mut calls = 0;
    for side in [Side::Left, Side::Left, Side::Right] {
        let op = EditOp::Place {
            source: source.clone(),
            target: Target::Window { side },
        };
        drag.propose(op, Bounds::default(), None, |_| {
            calls += 1;
            if side == Side::Left {
                Err(Refusal::SamePlace)
            } else {
                Err(Refusal::SmallestSize)
            }
        });
        assert_eq!(drag.target().is_some(), side == Side::Right);
    }
    assert_eq!(calls, 2);
}
