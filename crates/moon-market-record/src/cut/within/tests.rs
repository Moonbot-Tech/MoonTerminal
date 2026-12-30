use super::super::{Bounds, Conditions, Shot};

fn shots(from: f64) -> Conditions {
    Conditions {
        shot: Shot {
            down: Bounds::at_least(from),
            up: Bounds::at_least(from),
            within_s: 2,
        },
        ..Conditions::default()
    }
}

/// A set that was cut already can only be cut closer: everything looser would leave out, without a
/// word, what the first cut has dropped.
///
/// Mutation: compare the bounds and not the windows, the pads or the other movements, and a set cut
/// by shots answers a question about ranges.
#[test]
fn only_closer_conditions_are_within_those_a_set_was_cut_by() {
    let old = shots(3.0);
    assert!(shots(3.0).is_within(&old) && shots(5.0).is_within(&old));
    assert!(!shots(1.5).is_within(&old));
    let with = |change: fn(&mut Conditions)| {
        let mut new = shots(5.0);
        change(&mut new);
        new.is_within(&old)
    };
    // What needs a narrower window, a further condition or less around is still there.
    assert!(with(|of| of.shot.within_s = 1));
    assert!(with(|of| of.shot.up = Bounds::default()));
    assert!(with(|of| of.turnover.traded = Bounds::at_least(1e6)));
    assert!(with(|of| of.shot.down.to = Some(8.0)));
    assert!(with(|of| of.after_min = 5));
    // What needs more than was kept is not.
    assert!(!with(|of| of.shot.within_s = 5));
    assert!(!with(|of| of.range.moved = Bounds::at_least(9.0)));
    assert!(!with(|of| of.before_min = 60));
    // A volume alone makes moments the shots did not.
    let volume = Conditions {
        burst: Some(9.0),
        ..Conditions::default()
    };
    assert!(!volume.is_within(&old));
    // Cut by a volume, any movement of that volume is there, and none without it.
    let mut busy = shots(1.0);
    assert!(!busy.is_within(&volume));
    busy.burst = Some(9.0);
    assert!(busy.is_within(&volume));
    // An upper bound over one window says nothing of another.
    let mut quiet = shots(3.0);
    quiet.shot.down.to = Some(6.0);
    let mut quick = quiet;
    quick.shot.within_s = 1;
    assert!(quiet.is_within(&quiet) && !quick.is_within(&quiet));
    // Short stretches that were dropped do not come back.
    let long = Conditions {
        shortest_min: 45,
        ..old
    };
    assert!(!old.is_within(&long));
}
