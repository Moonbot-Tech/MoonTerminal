//! The two tuning pages over tape. "Entry/Exit" replays the report's trades with the terminal's
//! own model; "Backtest" runs the whole strategy over the recorded tapes with Moonbot's backtest
//! ([`super::tapes`]). What they are held against differs, so each has its own list, its own
//! figures and its own reads. What is asked of the user is the same — the parameters with V1 and
//! their ranges, the search and its answer, the write — and is one code, which takes the axis it
//! draws or works for.
//!
//! Each axis holds a state of its own ([`PerAxis`]): V1, ranges, ticks, search and settings. A
//! completion carries the axis it was started for, so an answer lands there whatever is on screen
//! by then, and a search runs on while the other axis is looked at.

use std::ops::{Deref, DerefMut, Index, IndexMut};

use moon_core::db::tuner::ticks::ModelSettings;
use moon_core::db::tuner::ticks::params::{ParamSection, TICK_PARAMS, TickParam};

use super::super::{StratMode, shared::TunerKind};
use super::tapes::library::{self, EngineState};
use crate::analytics::bg::ReadLane;

#[cfg(test)]
mod tests;

/// Which page a state or a completion belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(in crate::analytics) enum TicksAxis {
    /// "Entry/Exit": the terminal's own model of the entry and the exit.
    #[default]
    Model,
    /// "Backtest": Moonbot's backtest of the whole strategy.
    Backtest,
}

/// The shared texts that name the model or its trades, each with the key the backtest says
/// instead.
const BACKTEST_WORDS: &[(&str, &str)] = &[
    ("analytics.ticks.pick.loading", "analytics.backtest.loading"),
    ("analytics.ticks.sum.idle", "analytics.backtest.sum.idle"),
    (
        "analytics.ticks.sum.running",
        "analytics.backtest.sum.running",
    ),
    (
        "analytics.ticks.sum.running_whole",
        "analytics.backtest.sum.running_whole",
    ),
    ("analytics.ticks.sum.apply", "analytics.backtest.sum.apply"),
    (
        "analytics.ticks.sum.no_base",
        "analytics.backtest.sum.no_base",
    ),
    (
        "analytics.ticks.sum.dont_train_fact",
        "analytics.backtest.sum.no_base",
    ),
    (
        "analytics.ticks.sum.dont_holdout_fact",
        "analytics.backtest.sum.no_base",
    ),
    (
        "analytics.ticks.sum.dont_train",
        "analytics.backtest.sum.dont_train",
    ),
    (
        "analytics.ticks.sum.dont_holdout",
        "analytics.backtest.sum.dont_holdout",
    ),
    ("analytics.ticks.sum.whole", "analytics.backtest.sum.whole"),
    ("analytics.ticks.sum.small", "analytics.backtest.sum.small"),
    ("analytics.ticks.sum.hand", "analytics.backtest.sum.hand"),
    (
        "analytics.ticks.sum.too_few",
        "analytics.backtest.sum.too_few",
    ),
    (
        "analytics.ticks.sugg_too_few",
        "analytics.backtest.sum.too_few",
    ),
    (
        "analytics.ticks.sum.cannot_help",
        "analytics.backtest.sum.cannot_help",
    ),
    (
        "analytics.ticks.sum.col_base",
        "analytics.backtest.sum.col_base",
    ),
    ("analytics.ticks.sum.col_v1", "analytics.backtest.col.v1"),
    ("analytics.ticks.pick.col_v1", "analytics.backtest.col.v1"),
    (
        "analytics.ticks.sum.train_sub_purged",
        "analytics.backtest.sum.train_sub_purged",
    ),
    (
        "analytics.ticks.sum.hold_sub",
        "analytics.backtest.sum.hold_sub",
    ),
    (
        "analytics.ticks.sum.confirm_worse",
        "analytics.backtest.sum.confirm_worse",
    ),
    (
        "analytics.ticks.sum.cut_scope",
        "analytics.backtest.sum.cut_scope",
    ),
    (
        "analytics.ticks.warn_holdout_loses",
        "analytics.backtest.warn_holdout_loses",
    ),
    (
        "analytics.ticks.warn_whole_period",
        "analytics.backtest.warn_whole_period",
    ),
    ("analytics.ticks.sugg_no_tape", "analytics.backtest.no_tape"),
    (
        "analytics.ticks.sugg_one_kind",
        "analytics.backtest.sugg_one_kind",
    ),
    (
        "analytics.ticks.sugg_unanswered",
        "analytics.backtest.no_tape",
    ),
    ("analytics.ticks.sugg_risk", "analytics.backtest.sugg_risk"),
    (
        "analytics.ticks.cfg_dd_worse",
        "analytics.backtest.cfg_dd_worse",
    ),
    (
        "analytics.ticks.cfg_dd_worse_tip",
        "analytics.backtest.cfg_dd_worse_tip",
    ),
    (
        "analytics.ticks.cfg_wr_worse",
        "analytics.backtest.cfg_wr_worse",
    ),
    (
        "analytics.ticks.cfg_wr_worse_tip",
        "analytics.backtest.cfg_wr_worse_tip",
    ),
    (
        "analytics.ticks.suggest_all_tip",
        "analytics.backtest.suggest_all_tip",
    ),
    ("analytics.ticks.row_fixed", "analytics.backtest.row_fixed"),
    ("analytics.ticks.no_deals", "analytics.backtest.no_kind"),
    (
        "analytics.ticks.assumptions",
        "analytics.backtest.assumptions",
    ),
    (
        "analytics.ticks.trade_expand",
        "analytics.backtest.trade_expand",
    ),
    (
        "analytics.ticks.trade_collapse",
        "analytics.backtest.trade_collapse",
    ),
];

impl TicksAxis {
    /// The other axis.
    pub(in crate::analytics) fn other(self) -> Self {
        match self {
            Self::Model => Self::Backtest,
            Self::Backtest => Self::Model,
        }
    }

    /// The strategy-list mode this axis is the page of.
    pub(in crate::analytics::tuner) fn mode(self) -> StratMode {
        match self {
            Self::Model => StratMode::Ticks,
            Self::Backtest => StratMode::Backtest,
        }
    }

    /// The axis as the tuner's shared shell dispatches on it.
    pub(in crate::analytics::tuner) fn kind(self) -> TunerKind {
        TunerKind::Ticks(self)
    }

    /// Where the layout keeps the axis' settings.
    pub(in crate::analytics) fn layout_slot(
        self,
        layout: &mut moon_core::config::WindowLayout,
    ) -> &mut Option<moon_core::config::TicksAxisLayout> {
        match self {
            Self::Model => &mut layout.analytics_ticks,
            Self::Backtest => &mut layout.analytics_backtest,
        }
    }

    /// The lane of the axis' search.
    pub(in crate::analytics) const fn search_lane(self) -> ReadLane {
        match self {
            Self::Model => ReadLane::TicksSearch,
            Self::Backtest => ReadLane::TapesSearch,
        }
    }

    /// Where what the axis computes with stands. The model is part of the terminal and always
    /// there; the backtest's library is installed by the user.
    pub(in crate::analytics::tuner) fn engine(self) -> EngineState {
        match self {
            Self::Model => EngineState::Ready,
            Self::Backtest => library::state(),
        }
    }

    /// Whether the axis can compute at all now.
    pub(in crate::analytics::tuner) fn ready(self) -> bool {
        self.engine() == EngineState::Ready
    }

    /// The model's settings the axis runs under. The backtest reads none of them.
    pub(in crate::analytics::tuner) fn settings(self) -> ModelSettings {
        match self {
            Self::Model => super::model_cfg::current(),
            Self::Backtest => ModelSettings::default(),
        }
    }

    /// Whether a run of the axis reads the strategy field `key`. The backtest runs the whole
    /// strategy and reads every one.
    pub(in crate::analytics::tuner) fn reads(self, key: &str) -> bool {
        self == Self::Backtest || self.settings().entry_method.reads(key)
    }

    /// Whether the axis ticks a field of its grid for the search until the user says otherwise.
    ///
    /// The backtest ticks what "Entry/Exit" searches and what makes a strategy of its kind enter.
    /// The rest — filters, sessions, triggers, sizes — is there to be ticked, and all of it at once
    /// is a search of many minutes.
    pub(in crate::analytics::tuner) fn ticked_by_default(self, field: &TickParam) -> bool {
        let own = ParamSection::StrategySettings.schema_title();
        self == Self::Model
            || TICK_PARAMS.iter().any(|known| known.key == field.key)
            || (field.section.schema_title().trim()).eq_ignore_ascii_case(own)
    }

    /// The locale key this axis says `key` under: the key itself, or on "Backtest" the backtest's
    /// own where the text names the model or its trades.
    pub(in crate::analytics::tuner) fn words(self, key: &str) -> &str {
        match self {
            Self::Model => key,
            Self::Backtest => BACKTEST_WORDS
                .iter()
                .find(|(model, _)| *model == key)
                .map_or(key, |(_, own)| own),
        }
    }
}

/// One value per axis, read by the axis. By itself it is "Entry/Exit"'s, so that the code that is
/// that page's alone reads its state by its name.
pub(in crate::analytics) struct PerAxis<T> {
    model: T,
    backtest: T,
}

impl<T> PerAxis<T> {
    /// Make each axis' value.
    pub(in crate::analytics) fn new(make: impl Fn(TicksAxis) -> T) -> Self {
        Self {
            model: make(TicksAxis::Model),
            backtest: make(TicksAxis::Backtest),
        }
    }

    /// Both values.
    pub(in crate::analytics) fn iter_mut(&mut self) -> [&mut T; 2] {
        [&mut self.model, &mut self.backtest]
    }
}

impl<T> Deref for PerAxis<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.model
    }
}

impl<T> DerefMut for PerAxis<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.model
    }
}

impl<T> Index<TicksAxis> for PerAxis<T> {
    type Output = T;

    fn index(&self, axis: TicksAxis) -> &T {
        match axis {
            TicksAxis::Model => &self.model,
            TicksAxis::Backtest => &self.backtest,
        }
    }
}

impl<T> IndexMut<TicksAxis> for PerAxis<T> {
    fn index_mut(&mut self, axis: TicksAxis) -> &mut T {
        match axis {
            TicksAxis::Model => &mut self.model,
            TicksAxis::Backtest => &mut self.backtest,
        }
    }
}
