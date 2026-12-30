//! Read only the marks produced by the real editor frame in headless tests.

use super::*;

impl Tracking {
    /// Compare the stroke itself with the clipping mask, including a partial first row.
    pub(in crate::shell::editor) fn outline(&self) -> Option<Bounds<Pixels>> {
        self.0.borrow().outline
    }

    /// Record the actual outline paint, not merely the hidden id list.
    pub(in crate::shell::editor) fn highlighted(&self, host: &str) -> bool {
        self.0
            .borrow()
            .highlighted
            .iter()
            .any(|key| key.as_ref() == host)
    }

    /// Compare the unclipped faces observed by their live anchors with the actual drop surface.
    pub(in crate::shell::editor) fn lane_bounds(&self, row: &BarId) -> Option<Bounds<Pixels>> {
        self.0
            .borrow()
            .spots
            .iter()
            .find_map(|(hit, rect)| matches!(hit,Hit::Lane(id) if id==row).then_some(*rect))
    }

    /// Actual hit positions are also the fixture's input, including a menu above another row.
    pub(in crate::shell::editor) fn painted(&self, place: &str) -> Option<Bounds<Pixels>> {
        self.0.borrow().spots.iter().rev().find_map(|(hit, rect)| {
            matches!(hit, Hit::Button(id) | Hit::Folded(id) if id.as_str()==place).then_some(*rect)
        })
    }
}
