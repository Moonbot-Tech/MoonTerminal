//! Material-change policy for completed tuner snapshots, independent of report generations.

use moon_core::db::tuner::VarStats;

/// A completed run's own sample count and period end, before the first KPI refresh.
#[derive(Clone, Copy, Default)]
pub(super) struct SampleSnapshot(Option<(i64, i64)>);

impl SampleSnapshot {
    pub(super) fn from_count(n: i64, end: i64) -> Self {
        Self(Some((n, end)))
    }

    /// Warn after at least five new scoped trades and five percent growth, or a new period day.
    /// Without a completed run's baseline there is no evidence of a material change.
    pub(super) fn materially_changed(self, stats: Option<&Vec<VarStats>>, end: i64) -> bool {
        let Some((sample, previous_end)) = self.0 else {
            return false;
        };
        let threshold = 5.max(sample.saturating_add(19) / 20);
        end.div_euclid(86_400) > previous_end.div_euclid(86_400)
            || stats
                .and_then(|s| s.first())
                .is_some_and(|s| s.n.saturating_sub(sample) >= threshold)
    }
}

#[cfg(test)]
mod tests;
