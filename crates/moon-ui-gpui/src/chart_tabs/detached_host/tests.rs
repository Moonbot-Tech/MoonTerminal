//! Native clear colour of the detached chart in headless tests.

impl super::DetachedChartHost {
    /// Expose the clear colour handed to the native chart surface to headless tests.
    pub(crate) fn retained_ground(&self) -> crate::design::FacetGround {
        self.ground
    }
}
