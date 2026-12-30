//! Whether one set of conditions can bring back what another one has already dropped.

use super::{Bounds, Conditions, Shot};

/// Whether everything one pair of bounds lets through the other does too.
fn is_inside(new: Bounds, old: Bounds) -> bool {
    let from = old
        .from
        .is_none_or(|old| new.from.is_some_and(|new| new >= old));
    let to = old
        .to
        .is_none_or(|old| new.to.is_some_and(|new| new <= old));
    from && to
}

/// The same for a movement over a window: one that is as large in a shorter window is as large in the
/// longer one too, but an upper bound says nothing over another window.
fn is_movement_inside(new: Bounds, old: Bounds, (new_s, old_s): (i64, i64)) -> bool {
    old.asks() && is_inside(new, old) && (new_s == old_s || (new_s < old_s && old.to.is_none()))
}

impl Conditions {
    /// Whether all that these keep of a tape is within what `old` ones kept of it: where it is not, a
    /// collection cut by the old ones cannot answer these, for it no longer holds the rest.
    pub fn is_within(&self, old: &Conditions) -> bool {
        if old.keeps_all() {
            return true;
        }
        if self.keeps_all()
            || self.before_min > old.before_min
            || self.after_min > old.after_min
            || self.shortest_min < old.shortest_min
        {
            return false;
        }
        let volume = {
            let (new, old) = (self.turnover, old.turnover);
            !old.traded.asks() || (new.over == old.over && is_inside(new.traded, old.traded))
        };
        let burst = (old.burst).is_none_or(|old| self.burst.is_some_and(|new| new >= old));
        volume && burst && are_movements_within(self, old)
    }
}

/// Any one movement makes a moment, so each of the new ones has to be within the old one of its kind;
/// where the old conditions asked for none, every movement is.
fn are_movements_within(new: &Conditions, old: &Conditions) -> bool {
    let asks = |of: &Conditions| of.shot.down.asks() || of.shot.up.asks() || of.range.moved.asks();
    if !asks(old) {
        return true;
    }
    let within = |of: &Shot| i64::from(of.within_s);
    let shot = (within(&new.shot), within(&old.shot));
    let range = (new.range.over.seconds(), old.range.over.seconds());
    let kinds = [
        (new.shot.down, old.shot.down, shot),
        (new.shot.up, old.shot.up, shot),
        (new.range.moved, old.range.moved, range),
    ];
    asks(new)
        && (kinds.into_iter())
            .filter(|(new, ..)| new.asks())
            .all(|(new, old, windows)| is_movement_inside(new, old, windows))
}

#[cfg(test)]
mod tests;
