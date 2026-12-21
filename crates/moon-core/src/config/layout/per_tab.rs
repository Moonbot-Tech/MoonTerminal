//! Per-kind chart preferences and default inheritance.

use super::*;

impl WindowLayout {
    /// The candle settings a tab of this kind opens with.
    pub fn candle_view_for(
        &self,
        kind: super::chart_defaults::ChartTabKind,
    ) -> crate::market::candles::CandleViewCfg {
        self.kind_defaults(kind)
            .and_then(|d| d.candle_view)
            .unwrap_or(self.candle_view)
    }

    /// The chart graphics a tab of this kind opens with.
    pub fn chart_graphics_for(
        &self,
        kind: super::chart_defaults::ChartTabKind,
    ) -> ChartGraphicsCfg {
        self.kind_defaults(kind)
            .and_then(|d| d.chart_graphics)
            .unwrap_or(self.chart_graphics)
    }

    /// The captions a tab of this kind opens with.
    pub fn chart_labels_for(
        &self,
        kind: super::chart_defaults::ChartTabKind,
    ) -> &super::chart_labels::ChartLabelsCfg {
        // Stored, else the kind's own shipped set, else Main's — one chain, with "a kind may ship
        // its own captions" living on the KIND rather than as a branch here. The shipped set is
        // built once and shared: this is read on every settings comparison, and a fresh clone per
        // read would make a panel's signature differ from itself.
        self.kind_defaults(kind)
            .and_then(|d| d.chart_labels.as_ref())
            .or_else(|| kind.builtin_labels())
            .unwrap_or(&self.chart_labels)
    }

    /// The captions one kind holds OF ITS OWN, or `None` while it follows something else.
    ///
    /// A narrower question than [`Self::chart_labels_for`], and the one a migration has to ask: that
    /// one resolves the chain and always answers, so a caller using it could not tell a kind that
    /// stores a set from one that is merely following Main — and would freeze the follower on a
    /// copy by writing the resolved value back.
    pub fn stored_chart_labels(
        &self,
        kind: super::chart_defaults::ChartTabKind,
    ) -> Option<&super::chart_labels::ChartLabelsCfg> {
        self.kind_defaults(kind)?.chart_labels.as_ref()
    }

    /// Every chart-graphics default this layout STORES, to be edited in place: the base one, which
    /// is Main's, and then each kind that holds a value of its own. A kind that follows Main is not
    /// visited — it has nothing of its own, and the base already speaks for it.
    ///
    /// For a pass that must reach whatever a tab of ANY kind would open with, without splitting the
    /// kinds apart the way [`Self::set_chart_graphics_default`] does: writing through that one would
    /// freeze every following kind on a copy of Main.
    pub fn stored_chart_graphics_mut(&mut self) -> impl Iterator<Item = &mut ChartGraphicsCfg> {
        std::iter::once(&mut self.chart_graphics)
            .chain(self.chart_defaults_addto.chart_graphics.as_mut())
            .chain(self.chart_defaults_compare.chart_graphics.as_mut())
            .chain(self.chart_defaults_trade.chart_graphics.as_mut())
    }

    /// Store the candle default for one kind, reporting whether it actually moved.
    pub fn set_candle_view_default(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
        value: crate::market::candles::CandleViewCfg,
    ) -> bool {
        // No kind ships its own candles: every one of them follows Main until it is given a value.
        let split = self.split_defaults(
            |d| &mut d.candle_view,
            |l, k| l.candle_view_for(k),
            |_| false,
        );
        let moved = match self.kind_defaults_mut(kind) {
            Some(d) => d.candle_view.replace(value) != Some(value),
            None => std::mem::replace(&mut self.candle_view, value) != value,
        };
        split || moved
    }

    /// Store the graphics default for one kind, reporting whether it actually moved.
    pub fn set_chart_graphics_default(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
        value: ChartGraphicsCfg,
    ) -> bool {
        let split = self.split_defaults(
            |d| &mut d.chart_graphics,
            |l, k| l.chart_graphics_for(k),
            |_| false,
        );
        let moved = match self.kind_defaults_mut(kind) {
            Some(d) => d.chart_graphics.replace(value) != Some(value),
            None => std::mem::replace(&mut self.chart_graphics, value) != value,
        };
        split || moved
    }

    /// Store the caption default for one kind, reporting whether it actually moved.
    pub fn set_chart_labels_default(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
        value: super::chart_labels::ChartLabelsCfg,
    ) -> bool {
        let split = self.split_defaults(
            |d| &mut d.chart_labels,
            |l, k| l.chart_labels_for(k).clone(),
            // The trade window and a comparison both ship their own captions; see the guard inside.
            |k| k.builtin_labels().is_some(),
        );
        // `|` rather than `||`: the store must run even when the separation already reported a
        // change, or the pressed value would never be written.
        split | self.store_chart_labels(kind, value)
    }

    /// Store one kind's candles and NOTHING else, reporting whether they moved.
    ///
    /// The candle twin of [`Self::store_chart_labels`], for the same caller: a row inside the
    /// trade window records what THAT kind shows and makes no statement about the tab kinds, so
    /// the ⧉ press's separation pass must not run under it.
    ///
    /// Args:
    ///     kind: The kind whose candles are being stored.
    ///     value: The set to store.
    ///
    /// Returns:
    ///     Whether the stored value actually changed.
    pub fn store_candle_view(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
        value: crate::market::candles::CandleViewCfg,
    ) -> bool {
        match self.kind_defaults_mut(kind) {
            Some(d) => d.candle_view.replace(value) != Some(value),
            None => std::mem::replace(&mut self.candle_view, value) != value,
        }
    }

    /// Store one kind's graphics and NOTHING else; see [`Self::store_candle_view`].
    pub fn store_chart_graphics(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
        value: ChartGraphicsCfg,
    ) -> bool {
        match self.kind_defaults_mut(kind) {
            Some(d) => d.chart_graphics.replace(value) != Some(value),
            None => std::mem::replace(&mut self.chart_graphics, value) != value,
        }
    }

    /// Store one kind's captions and NOTHING else, reporting whether they moved.
    ///
    /// No separation of the other kinds: the caller is recording what ONE view is showing, not
    /// making a statement about the others. Separating them is a deliberate press with its own
    /// wording in the popup — a right-click toggle inside a window must not perform it silently.
    ///
    /// Args:
    ///     kind: The kind whose captions are being stored.
    ///     value: The set to store.
    ///
    /// Returns:
    ///     Whether the stored value actually changed.
    pub fn store_chart_labels(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
        value: super::chart_labels::ChartLabelsCfg,
    ) -> bool {
        match self.kind_defaults_mut(kind) {
            Some(d) => d.chart_labels.replace(value.clone()) != Some(value),
            None => std::mem::replace(&mut self.chart_labels, value.clone()) != value,
        }
    }

    /// Put one kind's candle default back to what the terminal ships, reporting whether it moved.
    ///
    /// Two different acts under one word, because "back to the shipped set" means two different
    /// things depending on where the kind's default lives:
    ///
    /// - a non-Main kind's slot is EMPTIED, so it follows again whatever it followed before anyone
    ///   pressed anything — its own built-in set where it has one, Main where it does not. Storing
    ///   today's shipped value instead would freeze the kind on a copy, and a later build that
    ///   improved that set would never reach the reader.
    /// - Main's default IS the base field and cannot be emptied, so it takes the shipped value —
    ///   through the setter, whose separation pass keeps the other kinds where they are. Without
    ///   that, resetting the main chart would drag every kind still following it along, which is
    ///   the one thing a per-kind reset must not do. The cost is deliberate and worth naming: a
    ///   kind that held nothing is left holding a copy of what it was showing, so it is now
    ///   detached from Main. Moving it instead — silently redressing tabs the reader did not tick
    ///   — is the worse of the two.
    ///
    /// "The shipped set" therefore means what the kind ships FOR THIS SETTING. The captions and
    /// the auto figures have one: a comparison and the trade window answer
    /// [`super::chart_defaults::ChartTabKind::builtin_labels`] for the captions, and every
    /// non-Main kind answers [`super::chart_defaults::ChartTabKind::builtin_auto_figures`] (Main's
    /// rows, switched off) for the auto figures. Candles and graphics ship none at all. For those
    /// — and for `AddTo`'s captions — an emptied slot means "follow Main again" rather than a set
    /// of its own.
    pub fn reset_candle_view_default(&mut self, kind: super::chart_defaults::ChartTabKind) -> bool {
        match self.kind_defaults_mut(kind) {
            Some(d) => d.candle_view.take().is_some(),
            None => {
                self.set_candle_view_default(kind, crate::market::candles::CandleViewCfg::default())
            }
        }
    }

    /// Put one kind's graphics default back to the shipped set; see
    /// [`Self::reset_candle_view_default`].
    pub fn reset_chart_graphics_default(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
    ) -> bool {
        match self.kind_defaults_mut(kind) {
            Some(d) => d.chart_graphics.take().is_some(),
            None => self.set_chart_graphics_default(kind, ChartGraphicsCfg::default()),
        }
    }

    /// Put one kind's caption default back to the shipped set; see
    /// [`Self::reset_candle_view_default`].
    ///
    /// Emptying the slot is what hands a comparison and the trade window their OWN shipped
    /// captions back, rather than Main's: both kinds answer
    /// [`super::chart_defaults::ChartTabKind::builtin_labels`].
    pub fn reset_chart_labels_default(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
    ) -> bool {
        match self.kind_defaults_mut(kind) {
            Some(d) => d.chart_labels.take().is_some(),
            None => {
                self.set_chart_labels_default(kind, super::chart_labels::ChartLabelsCfg::default())
            }
        }
    }

    /// The auto figures a tab of this kind opens with.
    ///
    /// Stored, else the kind's own shipped set, else Main's — the chain [`Self::chart_labels_for`]
    /// walks. Today every kind but Main ships its own (switched off), so only Main ever falls
    /// through to the base field; the chain is kept whole so that a kind which stops shipping one
    /// costs an arm in `builtin_auto_figures` and nothing here.
    pub fn auto_figures_for(
        &self,
        kind: super::chart_defaults::ChartTabKind,
    ) -> &super::auto_figures::AutoFiguresCfg {
        self.kind_defaults(kind)
            .and_then(|d| d.auto_figures.as_ref())
            .or_else(|| kind.builtin_auto_figures())
            .unwrap_or(&self.auto_figures)
    }

    /// The auto figures one kind holds OF ITS OWN, or `None` while it follows its built-in set.
    ///
    /// `None` for Main as well, exactly as [`Self::stored_chart_labels`] answers: Main's value is
    /// the base field, which a migration reads directly.
    pub fn stored_auto_figures(
        &self,
        kind: super::chart_defaults::ChartTabKind,
    ) -> Option<&super::auto_figures::AutoFiguresCfg> {
        self.kind_defaults(kind)?.auto_figures.as_ref()
    }

    /// Store the auto-figures default for one kind, reporting whether it actually moved.
    ///
    /// The separation pass runs as it does for the captions and skips every kind that ships its
    /// own set — today all of them but Main — so setting Main's default never freezes another kind
    /// on a copy.
    pub fn set_auto_figures_default(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
        value: super::auto_figures::AutoFiguresCfg,
    ) -> bool {
        let split = self.split_defaults(
            |d| &mut d.auto_figures,
            |l, k| l.auto_figures_for(k).clone(),
            |k| k.builtin_auto_figures().is_some(),
        );
        // `|` rather than `||`, for the reason `set_chart_labels_default` gives.
        split | self.store_auto_figures(kind, value)
    }

    /// Store one kind's auto figures and NOTHING else; see [`Self::store_chart_labels`].
    pub fn store_auto_figures(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
        value: super::auto_figures::AutoFiguresCfg,
    ) -> bool {
        match self.kind_defaults_mut(kind) {
            Some(d) => d.auto_figures.replace(value.clone()) != Some(value),
            None => std::mem::replace(&mut self.auto_figures, value.clone()) != value,
        }
    }

    /// Put one kind's auto figures back to the shipped set; see
    /// [`Self::reset_candle_view_default`]. A non-Main kind's slot is emptied, which hands it its
    /// own built-in set back rather than Main's. Main's list keeps the rows the Screener's Levels
    /// tab picks coins by: they were not what was reset.
    pub fn reset_auto_figures_default(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
    ) -> bool {
        match self.kind_defaults_mut(kind) {
            Some(d) => d.auto_figures.take().is_some(),
            None => self.copy_auto_figures(kind, super::auto_figures::AutoFiguresCfg::shipped()),
        }
    }

    /// Give `kind` the auto figures of another kind of chart, reporting whether they moved. Between
    /// Main and any other the Levels tab's share stays with Main's list, on both ways.
    pub fn copy_auto_figures(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
        value: super::auto_figures::AutoFiguresCfg,
    ) -> bool {
        let value = match kind {
            super::chart_defaults::ChartTabKind::Main => {
                let mut main = self.auto_figures.clone();
                main.take_chart_set(value);
                main
            }
            _ => value.for_another_chart(),
        };
        self.set_auto_figures_default(kind, value)
    }

    /// What the auto-figures popup opened for `set` shows and edits: the rows, with the switch and
    /// the opacity of that place. The Levels tab's rows are Main's, all of them.
    pub fn auto_figures_of(
        &self,
        set: super::auto_figures::AutoFigureSet,
    ) -> super::auto_figures::AutoFiguresCfg {
        use super::auto_figures::{AF_OPACITY_DEFAULT, AutoFigureSet, AutoFiguresCfg};
        match set {
            AutoFigureSet::Chart(kind) => self.auto_figures_for(kind).clone(),
            AutoFigureSet::LevelGrid => {
                let own = self.screener_levels.as_deref();
                AutoFiguresCfg {
                    enabled: own.and_then(|own| own.figures).unwrap_or(true),
                    opacity: own
                        .and_then(|own| own.figures_opacity)
                        .unwrap_or(AF_OPACITY_DEFAULT),
                    ..self.auto_figures.clone()
                }
            }
        }
    }

    /// Store what [`Self::auto_figures_of`] gave out for `set`, reporting whether it moved. From the
    /// Levels tab the rows reach Main's list; Main's switch and opacity stay, and the other way
    /// round.
    pub fn set_auto_figures_of(
        &mut self,
        set: super::auto_figures::AutoFigureSet,
        value: super::auto_figures::AutoFiguresCfg,
    ) -> bool {
        use super::auto_figures::{AF_OPACITY_DEFAULT, AutoFigureSet, AutoFiguresCfg};
        match set {
            AutoFigureSet::Chart(kind) => self.set_auto_figures_default(kind, value),
            AutoFigureSet::LevelGrid => {
                let moved = self.auto_figures_of(set) != value;
                if moved {
                    let own = self.screener_levels.get_or_insert_default();
                    own.figures = (!value.enabled).then_some(false);
                    own.figures_opacity =
                        (value.opacity != AF_OPACITY_DEFAULT).then_some(value.opacity);
                    let main = AutoFiguresCfg {
                        rows: value.rows,
                        ..self.auto_figures.clone()
                    };
                    self.set_auto_figures_default(super::chart_defaults::ChartTabKind::Main, main);
                }
                moved
            }
        }
    }

    /// Put `set` back to what it ships with, reporting whether it moved. Main's list loses only what
    /// belongs to that place: a chart's reset keeps the rows coins are picked by, the Levels tab's
    /// keeps the rows the chart draws.
    pub fn reset_auto_figures_of(&mut self, set: super::auto_figures::AutoFigureSet) -> bool {
        use super::auto_figures::{AF_OPACITY_DEFAULT, AutoFigureSet, AutoFiguresCfg};
        match set {
            AutoFigureSet::Chart(kind) => self.reset_auto_figures_default(kind),
            AutoFigureSet::LevelGrid => {
                let mut shipped = AutoFiguresCfg {
                    enabled: true,
                    opacity: AF_OPACITY_DEFAULT,
                    ..self.auto_figures.clone()
                };
                shipped.reset_picking();
                self.set_auto_figures_of(set, shipped)
            }
        }
    }

    /// What the Levels tab picks coins by and draws in its cells: the marked rows of Main's list,
    /// each as drawn, under the tab's own switch and opacity.
    pub fn picking_figures(&self) -> super::auto_figures::AutoFiguresCfg {
        let mut cfg = self.auto_figures_of(super::auto_figures::AutoFigureSet::LevelGrid);
        cfg.rows.retain(|row| row.picks_coins);
        for row in &mut cfg.rows {
            row.visible = true;
        }
        cfg
    }

    /// This kind's own defaults, or `None` for Main, whose defaults are the base fields.
    pub(super) fn kind_defaults(
        &self,
        kind: super::chart_defaults::ChartTabKind,
    ) -> Option<&super::chart_defaults::ChartTabDefaults> {
        match kind {
            super::chart_defaults::ChartTabKind::Main => None,
            super::chart_defaults::ChartTabKind::AddTo => Some(&self.chart_defaults_addto),
            super::chart_defaults::ChartTabKind::Compare => Some(&self.chart_defaults_compare),
            super::chart_defaults::ChartTabKind::Trade => Some(&self.chart_defaults_trade),
        }
    }

    pub(super) fn kind_defaults_mut(
        &mut self,
        kind: super::chart_defaults::ChartTabKind,
    ) -> Option<&mut super::chart_defaults::ChartTabDefaults> {
        match kind {
            super::chart_defaults::ChartTabKind::Main => None,
            super::chart_defaults::ChartTabKind::AddTo => Some(&mut self.chart_defaults_addto),
            super::chart_defaults::ChartTabKind::Compare => Some(&mut self.chart_defaults_compare),
            super::chart_defaults::ChartTabKind::Trade => Some(&mut self.chart_defaults_trade),
        }
    }

    /// Freeze the kinds this write is NOT addressing at what they currently show.
    ///
    /// Until the first press the two non-Main kinds hold nothing and follow Main, which is what a
    /// profile that never used the feature wants. The moment one kind is given its own value that
    /// stops being true: without this, setting the Main default would still drag the other two
    /// along, and the reader who just separated them would watch them move together anyway.
    ///
    /// Per SETTING, not per kind — separating the captions must not freeze the candles as well —
    /// and only where the value is still absent, so it can never overwrite a stored default.
    ///
    /// Returns whether it wrote anything, and the caller must fold that into its own "changed"
    /// answer: a press that stores a value already in the file still SPLIT the kinds apart, and
    /// reporting "nothing moved" would leave that split in memory only, to be lost on restart.
    fn split_defaults<T: Clone>(
        &mut self,
        slot: impl Fn(&mut super::chart_defaults::ChartTabDefaults) -> &mut Option<T>,
        base: impl Fn(&Self, super::chart_defaults::ChartTabKind) -> T,
        ships_builtin: impl Fn(super::chart_defaults::ChartTabKind) -> bool,
    ) -> bool {
        let mut wrote = false;
        // Every kind: `kind_defaults_mut` answers `None` for Main, whose defaults ARE the base
        // fields, so this needs no hand-kept list of "the others" — a new kind is covered by
        // adding it to `ALL` and nowhere else.
        for kind in super::chart_defaults::ChartTabKind::ALL {
            // A kind that SHIPS its own set does not follow Main and has nothing to be separated
            // from: freezing it here would copy today's built-in value into the profile, and the
            // reader would then be stuck on it — a later build could improve that set and never
            // reach them, because their file now holds a copy made the first time they pressed
            // "make default" on some entirely different kind.
            if ships_builtin(kind) {
                continue;
            }
            // Asked and released BEFORE the value is built, so the two borrows never overlap and
            // the value — a whole caption configuration — is only cloned for a slot that will
            // actually take it.
            let empty = match self.kind_defaults_mut(kind) {
                Some(defaults) => slot(defaults).is_none(),
                None => false,
            };
            if !empty {
                continue;
            }
            // Read per KIND rather than one Main value copied to all: the trade window's captions
            // do not follow Main, so freezing it at Main's set would replace the view the reader is
            // looking at with a different one the first time any OTHER kind's default was set.
            let value = base(self, kind);
            if let Some(defaults) = self.kind_defaults_mut(kind) {
                *slot(defaults) = Some(value);
                wrote = true;
            }
        }
        wrote
    }
}
