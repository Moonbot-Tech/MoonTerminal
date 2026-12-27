//! Strategy-sourced manual exits and hook selection.

use super::state::{ManualEdit, ManualView};
use super::terms::{exit_source, hook_of, is_hook, signed_stop_pct, strat_field_value};
use super::types::{FIELD_USE_HOOK_STRATEGY, ManualExit, MsExitOverlay};
use moon_core::config::GroupExitSettings;
use moon_core::feed::ClientSettingsEdit;
use moon_core::session::CoreId;

impl MsExitOverlay {
    /// Preserve each untouched strategy field, including stops outside the slider range.
    pub(super) fn stop(self, on: bool, pct: f64) -> (bool, f32) {
        (
            self.stop_on.unwrap_or(on),
            self.stop_pct.unwrap_or_else(|| signed_stop_pct(Some(pct))),
        )
    }
}

impl ManualView<'_> {
    /// A strategy owns the sell unless the core explicitly accepts toolbar targets.
    pub fn strategy_owns_sell(self, core: CoreId) -> bool {
        self.manual_strat_active(core).is_some()
            && !self.ignore_strat_sell_price(core).unwrap_or(false)
    }

    /// Read the current source, including after a hook change or an external edit.
    pub fn manual_exit_overlay(self, core: CoreId) -> Option<ManualExit> {
        self.manual_stop_and_exit(core).1
    }

    pub(super) fn strategy_overlay(
        self,
        core: CoreId,
        strategy: u64,
        locked: bool,
    ) -> Option<ManualExit> {
        let source = self.exit_source_strategy(core, strategy)?;
        let (on, pct, sell) = self.strategy_exit(core, source)?;
        let (stop_on, stop_pct) = self
            .state
            .ms_exit_local
            .get(&(core, strategy))
            .filter(|edit| edit.source == source && !locked)
            .copied()
            .unwrap_or_default()
            .stop(on, pct);
        Some(ManualExit {
            strategy,
            source,
            stop_on,
            stop_pct,
            take_profit_pct: (source == strategy && sell.is_finite() && sell >= 0.0)
                .then_some(sell),
        })
    }
}

impl ManualEdit<'_> {
    /// Only stop overrides are local to a strategy. A free TP or S edit belongs to the
    /// same saved generation as the next order. A locked edit must not fall through.
    pub(super) fn edit_manual_exit_overlay(
        &mut self,
        active_core: Option<CoreId>,
        edit: ClientSettingsEdit,
    ) -> bool {
        let Some(core) = active_core else {
            return false;
        };
        let (on, pct) = match edit {
            ClientSettingsEdit::PanicIfPriceDrop(on) => (Some(on), None),
            ClientSettingsEdit::StopLossPct(pct) => {
                (None, GroupExitSettings::canonical_stop_loss_pct(pct))
            }
            ClientSettingsEdit::TakeProfit { .. }
            | ClientSettingsEdit::ScalpTakeProfit(_)
            | ClientSettingsEdit::EngageMainTakeProfit
            | ClientSettingsEdit::SelectFixedSellSlot(_)
            | ClientSettingsEdit::SetFixedSellPct { .. } => {
                return self.view().strategy_owns_sell(core);
            }
            _ => return false,
        };
        let (stop, exit) = self.view().manual_stop_and_exit(core);
        if stop.locked() {
            return true;
        }
        let Some(current) = exit else {
            return false;
        };
        let local = self
            .state
            .ms_exit_local
            .entry((core, current.strategy))
            .or_default();
        if local.source != current.source {
            *local = MsExitOverlay {
                source: current.source,
                ..Default::default()
            };
        }
        local.stop_on = on.or(local.stop_on);
        local.stop_pct = pct.or(local.stop_pct);
        true
    }
}

impl ManualView<'_> {
    /// One strategy's `UseStopLoss`, `StopLoss` and `SellPrice` as the core would apply them.
    ///
    /// `None` only when the answer is not KNOWABLE yet: no such strategy, or no schema. The schema
    /// is what makes an absent field readable at all — the server omits every value equal to its
    /// default and the schema carries the non-zero ones, so without it "absent" cannot be told from
    /// "at its default". WITH it, an unresolved field IS the default: `UseStopLoss=No`,
    /// `StopLoss=0`, `SellPrice=0`. That is why the tuple carries plain values, not options: every
    /// element is a real answer, and a caller that cannot get one gets `None` for the whole thing.
    pub(super) fn strategy_exit(self, core: CoreId, strategy_id: u64) -> Option<(bool, f64, f64)> {
        let data = self.session.store().core(core)?;
        let row = data.strategies.iter().find(|s| s.id == strategy_id)?;
        let schema = data.schema.as_ref()?;
        let field = |name: &str| strat_field_value(row, Some(schema), name);
        Some((
            field("UseStopLoss").is_some_and(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "yes" | "true" | "1" | "on"
                )
            }),
            field("StopLoss")
                .and_then(|v| v.trim().parse::<f64>().ok())
                .unwrap_or(0.0),
            field("SellPrice")
                .and_then(|v| v.trim().parse::<f64>().ok())
                .unwrap_or(0.0),
        ))
    }

    /// The MoonHook strategy this one defers its exits to, as the CORE currently holds it.
    ///
    /// Empty means none. Moonbot substitutes the hook at order time — its log says `Manual strategy
    /// X turned into Hook Y` — and the order's exits then come from the hook, not from the selected
    /// strategy (`Using (strategy <Y>) Sell Price`). Only the STOP is readable from here: a hook
    /// carries `UseStopLoss`/`StopLoss` like any strategy, but its sell lives in
    /// `HookSellLevel`/`HookSellFixed` rather than the `SellPrice` every other kind uses — see
    /// [`ManualExit::take_profit_pct`].
    ///
    /// Read from `UseHookStrategy`, whose picklist moonproto builds from the local MoonHook
    /// strategies with an empty first item.
    pub fn strategy_hook(self, core: CoreId, strategy_id: u64) -> String {
        let Some(data) = self.session.store().core(core) else {
            return String::new();
        };
        let Some(row) = data.strategies.iter().find(|s| s.id == strategy_id) else {
            return String::new();
        };
        hook_of(row, data.schema.as_ref())
    }

    /// [`Self::strategy_hook`] with this terminal's own unconfirmed edit on top.
    ///
    /// The control that sent the edit has to keep showing what was chosen: a core takes a moment to
    /// echo a strategy back, and a dropdown that snaps to the old value in between reads as a click
    /// that did nothing. The confirmed value returns the moment the echo lands.
    pub fn strategy_hook_shown(self, core: CoreId, strategy_id: u64) -> String {
        let open = self
            .session
            .store()
            .core(core)
            .and_then(|data| data.strategy_edit(strategy_id));
        match open {
            // An open edit carries the strategy's DESIRED state whole, and a field equal to its
            // default is omitted from it — so an absent hook there means "no hook", not "this edit
            // says nothing about it". Falling back to the confirmed value instead would leave a
            // just-cleared hook on screen until the core echoed.
            Some(edit) => edit
                .fields
                .iter()
                .find(|(name, _)| name == FIELD_USE_HOOK_STRATEGY)
                .map(|(_, value)| value.trim().to_string())
                .unwrap_or_default(),
            None => self.strategy_hook(core, strategy_id),
        }
    }

    /// The MoonHook strategy carrying this name, when this core has one.
    ///
    /// Through [`exit_source`], the same resolver the exits go through, so a control that reveals
    /// "the hook this strategy uses" and the order that reads its stop can never mean two different
    /// strategies. The `0` is the unused no-hook fallback of that function: with a non-empty name
    /// it only ever answers the hook's own id.
    pub fn hook_strategy_id(self, core: CoreId, hook: &str) -> Option<u64> {
        let hook = hook.trim();
        if hook.is_empty() {
            return None;
        }
        exit_source(&self.session.store().core(core)?.strategies, hook, 0)
    }

    /// Names of this core's MoonHook strategies, in snapshot order — the picker's options.
    ///
    /// A strategy the core never named is skipped. `StrategyRow::name` is a DISPLAY name and
    /// substitutes `strat <id>` for those (`moon_strategy_ops::fields::strat_display_name`), which is not a
    /// name the core's own `UseHookStrategy` picklist carries — writing it would set a hook nothing
    /// on the core resolves. Duplicates go too: the field addresses a hook by name, so two rows
    /// sharing one are a choice this picker cannot make on the trader's behalf.
    pub fn hook_strategy_names(self, core: CoreId) -> Vec<String> {
        let Some(data) = self.session.store().core(core) else {
            return Vec::new();
        };
        let mut names: Vec<String> = Vec::new();
        for row in data.strategies.iter().filter(|row| is_hook(row)) {
            let name = row.name.trim();
            // The placeholder `strat <id>` spelling `moon_strategy_ops::fields::strat_display_name` puts on
            // an unnamed strategy, tested without allocating one to compare against.
            let placeholder = name
                .strip_prefix("strat ")
                .is_some_and(|rest| rest.parse::<u64>() == Ok(row.id));
            if name.is_empty() || placeholder {
                continue;
            }
            let name = name.to_string();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// Point one strategy at a MoonHook strategy, or clear it with an empty `hook`.
    ///
    /// This writes to the CORE's own strategy, exactly as the Strategies panel's field editor does
    /// and through the same command — it is the same setting, reachable from the popup that already
    /// names the strategy. Nothing local is touched: the exit overlay reads the new
    /// source once the core echoes the strategy back ([`MsExitOverlay::source`]), so a write the
    /// core refuses leaves the screen on the values still in force.
    ///
    /// Returns whether the command was queued; watching the edit's outcome and reporting it is the
    /// owner's.
    pub fn set_strategy_hook(self, core: CoreId, strategy_id: u64, hook: String) -> bool {
        let edits = vec![(
            strategy_id,
            vec![(FIELD_USE_HOOK_STRATEGY.to_string(), hook)],
        )];
        match self.session.edit_strategies(core, edits) {
            Ok(()) => true,
            Err(error) => {
                log::warn!(
                    "core {} strategy {strategy_id}: setting the hook failed: {error}",
                    moon_core::feed::core_label(core)
                );
                false
            }
        }
    }

    /// Whether this strategy's KIND exposes `field` in the schema the core sent.
    ///
    /// A field outside the kind's schema is dropped by the serializer, so the edit would be a
    /// silent no-op — and with no schema at all the whole batch is refused before it is staged.
    /// Both are "do not offer this control", which is why an absent schema answers `false`. The
    /// terminal's coin menu gates its own field edit the same way.
    pub fn strategy_has_field(self, core: CoreId, strategy_id: u64, field: &str) -> bool {
        let Some(data) = self.session.store().core(core) else {
            return false;
        };
        let Some(row) = data.strategies.iter().find(|s| s.id == strategy_id) else {
            return false;
        };
        let Some(schema) = data.schema.as_ref() else {
            return false;
        };
        schema
            .kinds
            .iter()
            .find(|kind| kind.ordinal == row.kind_ordinal)
            .is_some_and(|kind| {
                kind.sections
                    .iter()
                    .any(|section| section.fields.iter().any(|f| f.name == field))
            })
    }

    /// The strategy whose exits a manual order on `strategy_id` will actually carry.
    ///
    /// A named hook with zero distance leaves the selected Manual in control.
    /// A missing row cannot establish either strategy as the source.
    pub(super) fn exit_source_strategy(self, core: CoreId, strategy_id: u64) -> Option<u64> {
        let hook = self.strategy_hook(core, strategy_id);
        let data = self.session.store().core(core)?;
        let source = exit_source(&data.strategies, &hook, strategy_id)?;
        if source != strategy_id {
            let row = data.strategies.iter().find(|row| row.id == source)?;
            if strat_field_value(row, data.schema.as_ref(), "HookPriceDistance")
                .is_some_and(|value| value.trim().parse::<i32>() == Ok(0))
            {
                return Some(strategy_id);
            }
        }
        Some(source)
    }
}
