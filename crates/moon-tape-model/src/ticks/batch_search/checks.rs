//! What a search's answer rests on, as data: whether its gain is one deal's doing, and how the
//! values beside each changed one do. Both read the runs the search made; the neighbours it did
//! not price are one more batch per slice.

use super::pricer::{BatchPricer, Key};
use super::{Results, SampleItem};
use crate::ticks::params::ParamKind;
use crate::ticks::search::{Bases, Point, ReplayedDeal, SearchResult, VariantScore, fold};

/// A variant's gain on the strategies as they stand under the same engine, in the scope's metric.
/// A deal without a closed trade on one side counts as zero there.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gain {
    /// Over all the deals.
    pub total: f64,
    /// Of the deal that gained most; zero when none gained.
    pub best: f64,
    /// Deals the variant left open or the engine had no answer for: zero in the sums, so a gain
    /// beside them is not whole.
    pub unknown: usize,
}

impl Gain {
    /// The gain summed over each deal's result and its own gain.
    pub(super) fn of<'a>(deals: impl Iterator<Item = (&'a Results, f64)>) -> Self {
        deals.fold(Self::default(), |sum, (results, one)| Self {
            total: sum.total + one,
            best: sum.best.max(one),
            unknown: sum.unknown + usize::from(results.iter().any(ReplayedDeal::is_unknown)),
        })
    }

    /// The gain with the deal that gained most left out.
    pub fn without_best(&self) -> f64 {
        self.total - self.best
    }

    /// Whether there is a gain, whole and not one deal's doing.
    pub fn survives(&self) -> bool {
        self.unknown == 0 && self.total > 0.0 && self.without_best() > 0.0
    }

    /// The gain over the deals of both.
    pub fn with(&self, other: &Self) -> Self {
        Self {
            total: self.total + other.total,
            best: self.best.max(other.best),
            unknown: self.unknown + other.unknown,
        }
    }
}

/// The answer with one field a grid step away, the rest as answered.
#[derive(Clone, Debug)]
pub struct Neighbour {
    /// The field's value there, in strategy spelling.
    pub value: String,
    /// On the deals the search was fitted on.
    pub train: VariantScore,
    /// On the deals held back, when any were.
    pub holdout: Option<VariantScore>,
}

/// The values beside one changed number field.
#[derive(Clone, Debug)]
pub struct FieldNeighbours {
    pub key: String,
    /// The value answered.
    pub value: String,
    /// The grid step below; `None` at the grid's lower edge.
    pub below: Option<Neighbour>,
    /// The grid step above; `None` at the grid's upper edge.
    pub above: Option<Neighbour>,
}

impl FieldNeighbours {
    /// Whether the answer stands on an edge of its grid, where one side was never tried.
    pub fn at_edge(&self) -> bool {
        self.below.is_none() || self.above.is_none()
    }
}

/// What an answer rests on.
#[derive(Clone, Debug)]
pub struct Checks {
    /// Its gain on the deals it was fitted on.
    pub train: Gain,
    /// Its gain on the deals held back, when any were.
    pub holdout: Option<Gain>,
    /// Every changed number field with the values beside its own, by name; a switch and a choice
    /// have none.
    pub neighbours: Vec<FieldNeighbours>,
}

impl Checks {
    /// The gain over both slices.
    pub fn whole(&self) -> Gain {
        self.holdout
            .map_or(self.train, |holdout| self.train.with(&holdout))
    }
}

impl<D: SampleItem> BatchPricer<'_, D> {
    /// The checks of an answer, `None` when the run was cancelled under them.
    pub(super) fn checks(&self, found: &SearchResult) -> Option<Checks> {
        let (train, holdout) = self.slices();
        let owns = self.owns();
        let bases = Bases {
            owns: owns.iter().map(AsRef::as_ref).collect(),
            of_deal: Vec::new(),
        };
        let held = self.held();
        let point: Point = self
            .search
            .fields
            .iter()
            .filter_map(|field| {
                let (_, value) = found.values.iter().find(|(key, _)| key == field.key)?;
                Some((field.key, value.clone()))
            })
            .collect();
        // Every changed number field with the grid steps beside its value.
        let grids = self.params.grids;
        let mut beside = Vec::new();
        for (key, value) in &found.values {
            let field = self
                .search
                .fields
                .iter()
                .find(|field| field.key == key && field.kind == ParamKind::Num);
            let at = field.and_then(|field| {
                (0..grids.arity(field)).find(|&index| grids.spell(field, index) == *value)
            });
            let (Some(field), Some(at)) = (field, at) else {
                continue;
            };
            let step = |index: Option<usize>| {
                let index = index.filter(|&index| index < grids.arity(field))?;
                let value = grids.spell(field, index);
                let mut moved = point.clone();
                moved.insert(field.key, value.clone());
                Some((value, self.key(&bases, &moved, &held)))
            };
            beside.push((key, value, step(at.checked_sub(1)), step(Some(at + 1))));
        }
        let answer = self.key(&bases, &point, &held);
        let keys: Vec<Key> = std::iter::once(answer)
            .chain(
                beside
                    .iter()
                    .flat_map(|(_, _, below, above)| [below, above])
                    .flatten()
                    .map(|(_, key)| key.clone()),
            )
            .collect();
        let on_train = self.on_train(&train, &keys)?;
        let on_holdout: Option<Vec<Vec<Results>>> = if holdout.is_empty() {
            None
        } else {
            Some(self.by_deal(&holdout, &keys)?)
        };
        let holdout_gain = on_holdout
            .as_ref()
            .and_then(|results| Some(self.gain(&holdout, results.first()?)));
        let neighbour = |step: Option<(String, Key)>| {
            let (value, key) = step?;
            let at = keys.iter().position(|known| *known == key)?;
            Some(Neighbour {
                value,
                train: on_train.get(at)?.score.clone(),
                holdout: on_holdout.as_ref().and_then(|results| {
                    Some(fold(results.get(at)?.iter().flatten().cloned().collect()))
                }),
            })
        };
        Some(Checks {
            train: on_train.first()?.gain,
            holdout: holdout_gain,
            neighbours: beside
                .into_iter()
                .map(|(key, value, below, above)| FieldNeighbours {
                    key: key.clone(),
                    value: value.clone(),
                    below: neighbour(below),
                    above: neighbour(above),
                })
                .collect(),
        })
    }
}
