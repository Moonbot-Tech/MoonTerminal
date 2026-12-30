//! `Backend` methods for the figure and alert layer: toggling the selected figure's Alert flag,
//! removing a figure while disarming its core alert, and re-upserting an alert after an edit.
//! This child module keeps the implementation separate from `main.rs` while retaining access to
//! `Backend`'s private fields.

use moon_core::alert_blob;
use moon_core::config::RulerDrag;
use moon_core::figures::{
    AlertState, DrawStyle, Figure, FigureKind, FigureTool, ToolSetting, ToolSettings, tools::HLine,
};
use moon_core::session::CoreId;

use crate::Backend;

impl Backend {
    /// Keep a figure's keyboard owner alongside the selection, including on deselection.
    pub(crate) fn select_figure(
        &mut self,
        selection: Option<(CoreId, String, u64)>,
        host: Option<gpui::AnyWindowHandle>,
    ) {
        self.fig_selected_host = selection.as_ref().and(host);
        self.fig_selected = selection;
    }

    /// The command addresses the core UID both outside and inside the encoded object.
    fn send_figure_alert(
        &self,
        core: CoreId,
        market: &str,
        fig: &Figure,
        uid: u64,
        strategy: u64,
    ) -> anyhow::Result<()> {
        let blob = alert_blob::encode(
            &fig.kind,
            fig.color,
            fig.thickness,
            fig.line_kind,
            fig.created_ms,
            strategy,
            uid,
        )
        .ok_or_else(|| anyhow::anyhow!("figure has no chart-object encoding"))?;
        self.session
            .chart_alert_upsert(core, market.to_owned(), uid, blob)
    }

    /// The style the next figure of `tool` will be drawn in.
    ///
    /// A tool that has never been styled reads the shared default rather than an empty value, so a
    /// first figure looks like every other tool's first figure.
    pub(crate) fn fig_style(&self, tool: FigureTool) -> DrawStyle {
        self.fig_styles
            .get(tool.def().key)
            .copied()
            .unwrap_or_default()
    }

    /// The style of `tool`, for editing. Materialises the default on first use.
    pub(crate) fn fig_style_mut(&mut self, tool: FigureTool) -> &mut DrawStyle {
        self.fig_styles.entry(tool.def().key).or_default()
    }

    /// The switch defaults for `tool`, as a settings surface shows them.
    pub(crate) fn tool_settings(&self, tool: FigureTool) -> Vec<ToolSetting> {
        moon_core::figures::settings_of(tool, self.tool_switches(tool))
    }

    /// The raw stored overrides for `tool`, for snapshotting into a draft. Empty when the tool has
    /// never been touched, which is also what "everything at its own default" means.
    pub(crate) fn tool_switches(&self, tool: FigureTool) -> &ToolSettings {
        static NONE: std::sync::LazyLock<ToolSettings> =
            std::sync::LazyLock::new(ToolSettings::new);
        match self.fig_tool_settings.get(tool.def().key) {
            Some(map) => map,
            // Only the miss pays for the shared empty map; a hit never touches the lock.
            None => &NONE,
        }
    }

    /// Sets one switch default for `tool`, returning whether it changed.
    ///
    /// Stored SPARSELY: a value the tool would give anyway removes the entry instead of recording
    /// it. Otherwise a switch added to the tool later would be pinned by a map written before it
    /// existed, and "reset" would have no meaning. A key the tool does not offer is refused
    /// outright rather than stored, so nothing can accumulate that `settings_of` will never render
    /// and no map is allocated for a write that stores nothing.
    pub(crate) fn set_tool_setting(&mut self, tool: FigureTool, key: &str, on: bool) -> bool {
        let default = moon_core::figures::settings_of(tool, &ToolSettings::new());
        let Some(def_on) = default.iter().find(|s| s.key == key).map(|s| s.on) else {
            return false;
        };
        if def_on == on {
            let Some(map) = self.fig_tool_settings.get_mut(tool.def().key) else {
                return false;
            };
            let changed = map.remove(key).is_some();
            if map.is_empty() {
                self.fig_tool_settings.remove(tool.def().key);
            }
            return changed;
        }
        self.fig_tool_settings
            .entry(tool.def().key)
            .or_default()
            .insert(key.to_string(), on)
            != Some(on)
    }

    /// Whether `tool` takes part in the `switch_figure` cycle — Moonbot's `HotKey` checkbox.
    ///
    /// Reads the EXCLUSION list in `hotkeys.toml`, so a tool nobody has switched off answers `true`
    /// without an entry anywhere; see `HotkeysConfig::switch_figure_skip`.
    pub(crate) fn tool_in_cycle(&self, tool: FigureTool) -> bool {
        !self
            .config
            .hotkeys
            .switch_figure_skip
            .iter()
            .any(|key| key == tool.def().key)
    }

    /// Puts `tool` into the cycle or takes it out, returning whether anything changed.
    ///
    /// Marks the configuration for the coordination loop's routine save, like every other setting
    /// written from a panel rather than from the Settings window.
    pub(crate) fn set_tool_in_cycle(&mut self, tool: FigureTool, on: bool) -> bool {
        if self.tool_in_cycle(tool) == on {
            return false;
        }
        let key = tool.def().key;
        let edit = |skip: &mut Vec<String>| {
            if on {
                skip.retain(|held| held != key);
            } else if !skip.iter().any(|held| held == key) {
                skip.push(key.to_string());
            }
        };
        edit(&mut self.config.hotkeys.switch_figure_skip);
        // The Settings draft takes the same edit, for the reason
        // `settings::hotkeys::tab::confirm_core_pull` states about its own write: a later
        // "Settings > Save" starts from `preview` and copies it over `config`, so a draft that
        // never learned about this switch would silently roll it back to whatever the Settings
        // window held when it opened.
        if let Some(preview) = self.preview.as_mut() {
            edit(&mut preview.hotkeys.switch_figure_skip);
        }
        self.config_dirty = true;
        true
    }

    /// The tool the `switch_figure` hotkey advances to, honouring the exclusions.
    pub(crate) fn next_fig_tool(&self) -> FigureTool {
        self.fig_tool.next_allowed(|tool| self.tool_in_cycle(tool))
    }

    /// Deletes the last figure DRAWN on this chart — Moonbot's Ctrl+Z.
    ///
    /// A chart holding only the core's own alerts deletes nothing: they are not ours to remove, and
    /// removing one here would remove it on the core. Whether the KEY is then consumed is the
    /// caller's decision, not this answer — see `HotkeyAction::FigUndo`.
    ///
    /// The borrow is taken and released on its own line: `remove_figure` borrows the same `RefCell`
    /// mutably, and a `Ref` still alive across that call is a panic inside the frame loop.
    ///
    /// Args:
    ///     core: Core owning the chart.
    ///     market: Market the chart is showing.
    ///
    /// Returns:
    ///     Whether a figure was deleted.
    pub(crate) fn undo_last_figure(&mut self, core: CoreId, market: &str) -> bool {
        let last = self.figures.borrow().last_local(core, market);
        let Some(id) = last else {
            return false;
        };
        if crate::shell::editor::gate::selected_figure_edited(self)
            && self
                .fig_selected
                .as_ref()
                .is_some_and(|(c, m, i)| (*c, m.as_str(), *i) == (core, market, id))
        {
            return false;
        }
        self.remove_figure(core, market, id);
        true
    }

    /// Whether the Sells-to-zone drawing mode is armed.
    pub(crate) fn sells_zone_armed(&self) -> bool {
        self.sells_zone_arm.is_some()
    }

    /// Arms the Sells-to-zone drawing mode, or ends it when it is already armed.
    ///
    /// Arming selects the Zone tool and enables drawing, so each band is placed by the ordinary
    /// two-click figure path. It STAYS armed while band after band is drawn — spreading sells is
    /// aiming work, and the first band is rarely the last. The previous tool and drawing mode are
    /// remembered and put back by [`Self::disarm_sells_zone`], whichever way the mode ends.
    pub(crate) fn toggle_sells_zone_arm(&mut self) {
        if self.sells_zone_arm.is_some() {
            self.disarm_sells_zone();
            return;
        }
        self.cut_armed = false;
        self.sells_zone_arm = Some((self.fig_tool, self.fig_draw_mode));
        self.fig_tool = FigureTool::Channel;
        self.fig_draw_mode = true;
    }

    /// Ends the Sells-to-zone drawing mode, restoring the tool and drawing mode it interrupted.
    ///
    /// A no-op when nothing is armed, so every place that ends the mode — the repeated hotkey,
    /// Escape, a tool picked from the toolbar — can call it unconditionally.
    pub(crate) fn disarm_sells_zone(&mut self) {
        if let Some((tool, draw_mode)) = self.sells_zone_arm.take() {
            self.fig_tool = tool;
            self.fig_draw_mode = draw_mode;
        }
    }

    /// Whether the cut tool is in hand.
    pub(crate) fn cut_armed(&self) -> bool {
        self.cut_armed
    }

    /// Takes the cut tool in hand, or puts it down when it already is.
    pub(crate) fn toggle_cut(&mut self) {
        let was = self.cut_armed;
        self.end_tool_modes();
        self.cut_armed = !was;
    }

    /// Puts down whatever has the left button of a chart to itself, Sells-to-zone or the cut tool,
    /// and leaves the drawing state as it was before it.
    ///
    /// Returns:
    ///     Whether there was anything to put down.
    pub(crate) fn end_tool_modes(&mut self) -> bool {
        let was = self.sells_zone_armed() || self.cut_armed;
        self.disarm_sells_zone();
        self.cut_armed = false;
        was
    }

    /// Selects a drawing tool and enters drawing, as the toolbar and the per-tool hotkeys do.
    ///
    /// The single place that pair is written, so a caller cannot select a tool while leaving the
    /// Sells-to-zone mode armed — which would hand the next band drawn to the core as a live
    /// bulk move.
    pub(crate) fn select_fig_tool(&mut self, tool: FigureTool) {
        self.end_tool_modes();
        self.fig_tool = tool;
        self.fig_draw_mode = true;
    }

    /// Returns the core's default Alerts-strategy ID from `ServerConfig`, or zero when the core is
    /// absent. The setting is persisted as per-server metadata in `cfg/settings.toml`.
    pub(crate) fn alert_def_strategy(&self, core: CoreId) -> u64 {
        self.config
            .servers
            .iter()
            .find(|s| s.id == core)
            .map(|s| s.default_alert_strategy)
            .unwrap_or(0)
    }

    /// Sets the core's default Alerts-strategy ID. A changed value marks the configuration for the
    /// coordination loop's routine save; an unknown core or unchanged value is ignored.
    pub(crate) fn set_alert_def_strategy(&mut self, core: CoreId, strategy_id: u64) {
        if self.alert_def_strategy(core) != strategy_id {
            self.manual_mut()
                .set_default_alert_strategy(core, strategy_id);
        }
    }

    /// Toggles the selected figure's Alert flag. See [`Self::set_figure_alert`] for what arming and
    /// disarming actually do; this is the hotkey's entry point and only resolves WHICH figure.
    /// Returns `false` when nothing is selected.
    pub(crate) fn toggle_selected_figure_alert(&mut self) -> bool {
        if crate::shell::editor::gate::selected_figure_edited(self) {
            return false;
        }
        let Some((core, market, id)) = self.fig_selected.clone() else {
            return false;
        };
        let Some(armed) = self
            .figures
            .borrow()
            .get(core, &market, id)
            .map(|f| f.alert)
        else {
            return false;
        };
        self.set_figure_alert(core, &market, id, !armed)
    }

    /// Sets a figure's Alert flag: upserting the chart alert when arming it and deleting the core
    /// alert when disarming it. A newly armed figure with no strategy inherits the core's nonzero
    /// default strategy.
    ///
    /// The single place the flag is written AND the rule it must obey — so the hotkey over a chart
    /// and the Alerts panel's checkbox cannot arm a figure two different ways, and a surface that
    /// greys its control is only DRAWING a refusal this function makes. Returns whether anything
    /// changed; a missing figure, an unchanged flag and every refusal return `false`.
    pub(crate) fn set_figure_alert(
        &mut self,
        core: CoreId,
        market: &str,
        id: u64,
        on: bool,
    ) -> bool {
        if !self.core_can_command(core) {
            return false;
        }
        let default_strategy = self.alert_def_strategy(core);
        self.figures.borrow_mut().edit(core, market, id, |fig| {
            if fig.alert == on || (on && !fig.can_alert()) {
                return false;
            }
            let strategy = if on && fig.strategy_id == 0 {
                default_strategy
            } else {
                fig.strategy_id
            };
            let uid = if on { fig.arm_uid() } else { fig.obj_uid() };
            let sent = if on {
                self.send_figure_alert(core, market, fig, uid, strategy)
            } else {
                self.session
                    .chart_alert_delete(core, market.to_owned(), uid)
            };
            if let Err(error) = sent {
                log::warn!("chart alert not sent for figure {id} on {market}: {error}");
                return false;
            }
            fig.strategy_id = strategy;
            fig.alert = on;
            if on {
                fig.alert_uid = Some(uid);
                fig.alert_state = AlertState::Sent;
            } else if !fig.has_alert() {
                fig.alert_state = AlertState::Disarming;
            }
            true
        })
    }

    /// The modifier that turns a left drag over a chart into the percent ruler, as the settings
    /// window has it now while one is open.
    pub(crate) fn ruler_drag(&self) -> RulerDrag {
        self.preview
            .as_ref()
            .unwrap_or(&self.config)
            .hotkeys
            .ruler_drag
    }

    /// Draw a horizontal line at `price` and arm it, for a surface that asks for an alert rather than
    /// for a figure: in the style the tool draws in, with everything [`Self::set_figure_alert`]
    /// gives an armed line. A line whose alert was refused or not sent is taken back, so nothing is
    /// left behind that looks like an alert and is none.
    ///
    /// Returns:
    ///     Whether the alert was sent.
    pub(crate) fn place_alert_line(&mut self, core: CoreId, market: &str, price: f64) -> bool {
        if !(price.is_finite() && price > 0.0) || !self.core_can_command(core) {
            return false;
        }
        let line = Figure::new(
            FigureKind::HLine(HLine { price }),
            self.fig_style(FigureTool::HLine),
            moon_chart::paint::now_unix_ms(),
        );
        let id = self.figures.borrow_mut().add(core, market, line);
        let sent = self.set_figure_alert(core, market, id, true);
        if !sent {
            self.remove_figure(core, market, id);
        }
        sent
    }

    /// Whether a core is in a state that can carry a command it will not be asked twice for.
    ///
    /// `Ready` is the same test the Analytics purge and the tuner's core menu apply before offering
    /// an action; chart alerts need it because the worker attempts the call once, logs a failure and
    /// moves on.
    pub(crate) fn core_can_command(&self, core: CoreId) -> bool {
        self.session
            .store()
            .core(core)
            .is_some_and(|c| c.status == moon_core::feed::ConnStatus::Ready)
    }

    /// Leave the drawing in reach for a retry if the core could not be asked to disarm it.
    pub(crate) fn remove_figure(&mut self, core: CoreId, market: &str, id: u64) {
        if let Some(fig) = self.figures.borrow().get(core, market, id)
            && fig.has_alert()
            && let Err(error) =
                self.session
                    .chart_alert_delete(core, market.to_owned(), fig.obj_uid())
        {
            log::warn!("chart alert deletion not sent for figure {id} on {market}: {error}");
            return;
        }
        self.figures.borrow_mut().remove(core, market, id);
        if self
            .fig_selected
            .as_ref()
            .is_some_and(|(c, m, i)| *c == core && m == market && *i == id)
        {
            self.select_figure(None, None);
        }
    }

    /// Shares a figure with every core on its market, or takes the sharing back.
    ///
    /// A shared figure is drawn on this market's chart whichever core the chart belongs to, while
    /// still being owned — and persisted — by the core it was drawn on. Refused for an armed or
    /// server-owned figure; see `Figure::can_share`.
    pub(crate) fn set_figure_shared(&mut self, core: CoreId, market: &str, id: u64, shared: bool) {
        if !self
            .figures
            .borrow_mut()
            .set_shared(core, market, id, shared)
        {
            return;
        }
        // Un-sharing from a chart that does not own the figure makes it vanish there. Drop the
        // selection with it, or the Delete/Alert hotkeys would keep pointing at a figure this
        // chart can no longer see and silently do nothing.
        let still_visible = self
            .figures
            .borrow()
            .visible(core, market)
            .any(|f| f.id == id);
        if !still_visible
            && self
                .fig_selected
                .as_ref()
                .is_some_and(|(c, m, i)| *c == core && m == market && *i == id)
        {
            self.select_figure(None, None);
        }
    }

    /// Sets a figure's Alerts-strategy ID, where zero means no strategy. A changed value marks the
    /// figure store for persistence and, for a confirmed figure, re-upserts a blob carrying the ID at
    /// offset 32. A missing figure or unchanged value is ignored.
    pub(crate) fn set_figure_strategy(
        &mut self,
        core: CoreId,
        market: &str,
        id: u64,
        strategy_id: u64,
    ) {
        self.figures.borrow_mut().edit(core, market, id, |f| {
            if f.strategy_id == strategy_id {
                return false;
            }
            if f.alert {
                if !f.alert_at_drawing() || !self.core_can_command(core) {
                    return false;
                }
                if let Err(error) =
                    self.send_figure_alert(core, market, f, f.obj_uid(), strategy_id)
                {
                    log::warn!(
                        "chart alert strategy not sent for figure {id} on {market}: {error}"
                    );
                    return false;
                }
                f.alert_state = AlertState::Sent;
            }
            f.strategy_id = strategy_id;
            true
        });
    }

    /// Only a deliberate move can replace known different geometry.
    pub(crate) fn reupsert_figure_alert(&self, core: CoreId, market: &str, id: u64) {
        self.figures.borrow_mut().edit(core, market, id, |fig| {
            if !fig.can_move_alert() {
                return false;
            }
            let state = if !self.core_can_command(core) {
                AlertState::DifferentGeometry
            } else if let Err(error) =
                self.send_figure_alert(core, market, fig, fig.obj_uid(), fig.strategy_id)
            {
                log::warn!("chart alert update not sent for figure {id} on {market}: {error}");
                AlertState::DifferentGeometry
            } else {
                AlertState::Sent
            };
            std::mem::replace(&mut fig.alert_state, state) != state
        });
    }
}
