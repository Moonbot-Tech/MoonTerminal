//! The terminal's side of manual trading: [`Backend`]'s delegates into
//! [`moon_app::manual_trading`].
//!
//! The logic lives in the GUI-free `moon-app` crate and runs on [`ManualView`] / [`ManualEdit`],
//! which borrow the [`ManualTrading`] state together with the session and config it reads. Only
//! this file knows [`Backend`]: it builds the views from the backend's fields and keeps the
//! backend's method names as one-line delegates, resolving here the inputs that are terminal
//! concepts — a window group's active trading core, the strategy-edit toast queue, and the words
//! of the terminal's dictionary.

#[cfg(test)]
mod tests;

pub(crate) use moon_app::manual_trading::{
    FIELD_USE_HOOK_STRATEGY, IGNORE_SELL_LOCAL_TTL, MANUAL_STRATEGY_KIND, ManualSource, ManualStop,
    ManualTrading, hook_of, manual_strategy_id, strat_field_value,
};
use moon_app::manual_trading::{ManualEdit, ManualOrderRefusal, ManualOrderTerms, ManualView};

use crate::Backend;
use moon_core::config::{GroupExitSettings, MANUAL_STRAT_SLOTS, StratSlot};
use moon_core::feed::ClientSettingsEdit;
use moon_core::session::CoreId;

impl Backend {
    /// Borrow manual trading read-only, together with the session and config it reads.
    pub(crate) fn manual(&self) -> ManualView<'_> {
        ManualView {
            state: &self.manual,
            session: &self.session,
            config: &self.config,
        }
    }

    /// Borrow manual trading for a write: its state, the config it edits, the open Settings draft
    /// every config edit mirrors into, and the flag that schedules the save.
    pub(crate) fn manual_mut(&mut self) -> ManualEdit<'_> {
        ManualEdit {
            state: &mut self.manual,
            session: &self.session,
            config: &mut self.config,
            preview: &mut self.preview,
            config_dirty: &mut self.config_dirty,
        }
    }

    /// See [`ManualView::prospective_order_usd`].
    pub(crate) fn prospective_order_usd(&self, core: CoreId) -> Option<f64> {
        self.manual().prospective_order_usd(core)
    }

    /// See [`ManualView::manual_order_terms`]; a refusal is put into words here, in the locale in
    /// force at the click, for the notification that shows it.
    pub(crate) fn manual_order_terms(
        &self,
        core: CoreId,
        market: &str,
        price: f64,
        short: bool,
        size_base_override: Option<f64>,
    ) -> Result<ManualOrderTerms, (&'static str, String)> {
        self.manual()
            .manual_order_terms(core, market, price, short, size_base_override)
            .map_err(|refusal| {
                (
                    refusal_kind(&refusal),
                    manual_order_refusal_text(&refusal, market),
                )
            })
    }

    /// A marked pane overrides size ownership without moving core-wide commands.
    pub(crate) fn size_core(&self, group: &str) -> Option<CoreId> {
        self.header_chart_core(group)
            .or_else(|| self.active_trade_core(group))
    }

    /// Keep a private editor tied to the generation it was opened on.
    pub(crate) fn size_owner(&self, group: &str) -> Option<CoreId> {
        self.manual().manual_write_core(self.size_core(group))
    }

    /// Write to the same generation the size strip reads.
    pub(crate) fn set_order_size_value(&mut self, group: &str, ix: usize, value: f64) {
        let active = self.size_core(group);
        self.manual_mut()
            .set_order_size_value(group, active, ix, value);
    }

    /// See [`ManualEdit::edit_group_exit`]; the group's active trading core is resolved once,
    /// here, for every step of the edit — nothing the edit writes can move it.
    pub(crate) fn edit_group_exit(&mut self, group: &str, edit: ClientSettingsEdit) -> bool {
        let active = self.active_trade_core(group);
        self.manual_mut().edit_group_exit(group, active, edit)
    }

    /// See [`ManualView::manual_exit_overlay`].
    pub(crate) fn manual_exit_overlay(
        &self,
        core: CoreId,
    ) -> Option<moon_app::manual_trading::ManualExit> {
        self.manual().manual_exit_overlay(core)
    }

    /// See [`ManualView::strategy_hook_shown`].
    pub(crate) fn strategy_hook_shown(&self, core: CoreId, strategy_id: u64) -> String {
        self.manual().strategy_hook_shown(core, strategy_id)
    }

    /// See [`ManualView::hook_strategy_id`].
    pub(crate) fn hook_strategy_id(&self, core: CoreId, hook: &str) -> Option<u64> {
        self.manual().hook_strategy_id(core, hook)
    }

    /// See [`ManualView::hook_strategy_names`].
    pub(crate) fn hook_strategy_names(&self, core: CoreId) -> Vec<String> {
        self.manual().hook_strategy_names(core)
    }

    /// See [`ManualView::set_strategy_hook`]. A queued edit is handed to the strategy-edit watch
    /// here: the popup it is clicked from has no window of its own, so an outcome other than a
    /// clean confirmation can only be reported through the shell's toast queue — the same route the
    /// coin menu's field edit uses. Quietly: the picker already shows what was chosen, and a toast
    /// per pick would be noise.
    ///
    /// Returns whether the command was queued.
    pub(crate) fn set_strategy_hook(
        &mut self,
        core: CoreId,
        strategy_id: u64,
        hook: String,
    ) -> bool {
        // The label the outcome is reported under, worded before the hook is handed over.
        let label = if hook.trim().is_empty() {
            rust_i18n::t!("header.ms_hook_none").to_string()
        } else {
            hook.trim().to_string()
        };
        if !self.manual().set_strategy_hook(core, strategy_id, hook) {
            return false;
        }
        self.watch_strategy_edit_quiet(core, strategy_id, label);
        true
    }

    /// See [`ManualView::strategy_has_field`].
    pub(crate) fn strategy_has_field(&self, core: CoreId, strategy_id: u64, field: &str) -> bool {
        self.manual().strategy_has_field(core, strategy_id, field)
    }

    /// See [`ManualEdit::set_core_own_trade`].
    pub(crate) fn set_core_own_trade(&mut self, core: CoreId, on: bool) {
        self.manual_mut().set_core_own_trade(core, on);
    }

    /// See [`ManualView::manual_display_matches_write`], against the group's active trading core.
    pub(crate) fn manual_display_matches_write(
        &self,
        group: &str,
        display_core: Option<CoreId>,
    ) -> bool {
        self.manual()
            .manual_display_matches_write(self.active_trade_core(group), display_core)
    }

    /// See [`ManualView::effective_order_size_state`].
    pub(crate) fn effective_order_size_state(
        &self,
        group: &str,
        core: Option<CoreId>,
    ) -> ([f64; 6], usize, ManualSource) {
        self.manual().effective_order_size_state(group, core)
    }

    /// Seed wheel and inline edits from the current size owner.
    pub(crate) fn write_aligned_order_sizes(&self, group: &str) -> ([f64; 6], usize) {
        self.manual()
            .write_aligned_order_sizes(group, self.size_core(group))
    }

    /// See [`ManualView::effective_group_exit`].
    pub(crate) fn effective_group_exit(
        &self,
        group: &str,
        core: Option<CoreId>,
    ) -> (GroupExitSettings, ManualSource) {
        self.manual().effective_group_exit(group, core)
    }

    /// See [`ManualView::write_aligned_group_exit`], against the group's active trading core.
    pub(crate) fn write_aligned_group_exit(&self, group: &str) -> GroupExitSettings {
        self.manual()
            .write_aligned_group_exit(group, self.active_trade_core(group))
    }

    /// Size keys and clicks select the same generation.
    pub(crate) fn set_order_size_sel(&mut self, group: &str, ix: usize) {
        let active = self.size_core(group);
        self.manual_mut().set_order_size_sel(group, active, ix);
    }

    /// See [`ManualView::is_panic_armed`].
    pub(crate) fn is_panic_armed(&self, core: CoreId, market: &str) -> bool {
        self.manual().is_panic_armed(core, market)
    }

    /// See [`ManualEdit::toggle_panic_sell`].
    pub(crate) fn toggle_panic_sell(&mut self, core: CoreId, market: String) -> bool {
        self.manual_mut().toggle_panic_sell(core, market)
    }

    /// A rejected send needs feedback while a press in the debounce interval stays quiet.
    pub(crate) fn panic_sell_hotkey(
        &mut self,
        core: CoreId,
        market: String,
    ) -> moon_app::manual_trading::PanicPress {
        self.manual_mut().panic_sell_hotkey_result(core, market)
    }

    /// See [`ManualEdit::tick_panic_local`].
    pub(crate) fn tick_panic_local(&mut self) -> bool {
        self.manual_mut().tick_panic_local()
    }

    /// Keep the attempted count so the UI can report a partial cancellation.
    pub(crate) fn cancel_all_buys_for_core(
        &self,
        core: CoreId,
    ) -> moon_app::manual_trading::BuyCancelReport {
        self.manual().cancel_all_buys_for_core_report(core)
    }

    /// The fleet operation uses the same accounting as a single core.
    pub(crate) fn cancel_all_buys_all_cores(&self) -> moon_app::manual_trading::BuyCancelReport {
        self.manual().cancel_all_buys_all_cores_report()
    }

    /// See [`ManualView::market_position_short`].
    pub(crate) fn market_position_short(&self, core: CoreId, market: &str) -> bool {
        self.manual().market_position_short(core, market)
    }

    /// See [`ManualView::cancel_buy_orders`].
    pub(crate) fn cancel_buy_orders(&self, core: CoreId, market: &str) -> usize {
        self.manual().cancel_buy_orders(core, market)
    }

    /// See [`ManualView::strat_slots`].
    pub(crate) fn strat_slots(&self, core: CoreId) -> Option<[StratSlot; MANUAL_STRAT_SLOTS]> {
        self.manual().strat_slots(core)
    }

    /// See [`ManualEdit::set_strat_slot_show`].
    pub(crate) fn set_strat_slot_show(&mut self, core: CoreId, ix: usize, show: bool) {
        self.manual_mut().set_strat_slot_show(core, ix, show);
    }

    /// See [`ManualEdit::pull_strat_slots_from_core`].
    pub(crate) fn pull_strat_slots_from_core(&mut self, core: CoreId) -> bool {
        self.manual_mut().pull_strat_slots_from_core(core)
    }

    /// See [`ManualEdit::set_ignore_strat_sell_price`].
    pub(crate) fn set_ignore_strat_sell_price(&mut self, core: CoreId, on: bool) {
        self.manual_mut().set_ignore_strat_sell_price(core, on);
    }

    /// See [`ManualView::ignore_strat_sell_price`].
    pub(crate) fn ignore_strat_sell_price(&self, core: CoreId) -> Option<bool> {
        self.manual().ignore_strat_sell_price(core)
    }

    /// See [`ManualEdit::set_strat_slot_strategy`].
    pub(crate) fn set_strat_slot_strategy(&mut self, core: CoreId, ix: usize, strategy: String) {
        self.manual_mut()
            .set_strat_slot_strategy(core, ix, strategy);
    }

    /// See [`ManualView::ms_mb_logic`].
    pub(crate) fn ms_mb_logic(&self, core: CoreId) -> bool {
        self.manual().ms_mb_logic(core)
    }

    /// See [`ManualEdit::set_ms_mb_logic`].
    pub(crate) fn set_ms_mb_logic(&mut self, core: CoreId, on: bool) {
        self.manual_mut().set_ms_mb_logic(core, on);
    }

    /// See [`ManualView::manual_stop_and_exit`].
    pub(crate) fn manual_stop_and_exit(
        &self,
        core: Option<CoreId>,
    ) -> (ManualStop, Option<moon_app::manual_trading::ManualExit>) {
        core.map(|core| self.manual().manual_stop_and_exit(core))
            .unwrap_or((ManualStop::Free, None))
    }

    /// See [`ManualEdit::queue_visible_stop`].
    pub(crate) fn queue_visible_stop(
        &mut self,
        core: CoreId,
        market: &str,
        price: f64,
        short: bool,
        exit: GroupExitSettings,
    ) -> Option<moon_core::feed::StopArm> {
        self.manual_mut()
            .queue_visible_stop(core, market, price, short, exit)
    }

    /// See [`ManualEdit::queue_position_stop_carry`].
    pub(crate) fn queue_position_stop_carry(
        &mut self,
        core: CoreId,
        market: &str,
    ) -> Vec<moon_core::feed::StopArm> {
        self.manual_mut().queue_position_stop_carry(core, market)
    }

    /// See [`ManualEdit::tick_pending_stops`].
    pub(crate) fn tick_pending_stops(&mut self) -> (bool, Vec<(CoreId, String)>) {
        self.manual_mut().tick_pending_stops()
    }

    /// See [`ManualEdit::sync_manual_settings`].
    pub(crate) fn sync_manual_settings(&mut self) {
        self.manual_mut().sync_manual_settings();
    }

    /// See [`ManualEdit::set_manual_strat`].
    pub(crate) fn set_manual_strat(&mut self, core: CoreId, on: bool, id: u64) -> u64 {
        self.manual_mut().set_manual_strat(core, on, id)
    }

    /// See [`ManualView::selected_manual_strategy_name`].
    pub(crate) fn selected_manual_strategy_name(&self, core: CoreId) -> Option<&str> {
        self.manual().selected_manual_strategy_name(core)
    }

    /// See [`ManualEdit::tick_manual_strat_seed`].
    pub(crate) fn tick_manual_strat_seed(&mut self) -> bool {
        self.manual_mut().tick_manual_strat_seed()
    }

    /// See [`ManualView::manual_strat_state`].
    pub(crate) fn manual_strat_state(&self, core: CoreId) -> (bool, u64) {
        self.manual().manual_strat_state(core)
    }

    /// See [`ManualView::manual_strat_unresolved`].
    pub(crate) fn manual_strat_unresolved(&self, core: CoreId) -> Option<&str> {
        self.manual().manual_strat_unresolved(core)
    }
}

/// Put a manual-order refusal into the words the trader reads, in the locale in force now.
fn manual_order_refusal_text(refusal: &ManualOrderRefusal, market: &str) -> String {
    use rust_i18n::t;
    match refusal {
        ManualOrderRefusal::MissingCore => t!("errors.order_core", market = market).to_string(),
        ManualOrderRefusal::MissingSize => t!("errors.order_size", market = market).to_string(),
        ManualOrderRefusal::MarketUnknown => t!("errors.order_rules", market = market).to_string(),
        ManualOrderRefusal::NoRate => t!("errors.order_rate", market = market).to_string(),
        ManualOrderRefusal::BelowMinimum { usd, minimum } => t!(
            "errors.order_minimum",
            market = market,
            usd = usd,
            minimum = minimum
        )
        .to_string(),
        ManualOrderRefusal::MissingStrategy(name) => {
            t!("errors.order_strategy", market = market, name = name).to_string()
        }
        ManualOrderRefusal::CompactMissing { core, market } => rust_i18n::t!(
            "errors.manual_order_compact_missing",
            core = moon_core::feed::core_label(*core).identity(),
            market = market
        )
        .to_string(),
        ManualOrderRefusal::QuoteMismatch {
            core,
            account,
            market,
            quote,
        } => rust_i18n::t!(
            "errors.manual_order_quote",
            core = moon_core::feed::core_label(*core).identity(),
            account = account,
            market = market,
            quote = quote
        )
        .to_string(),
    }
}

/// Keep payloads such as strategy and account names out of the refusal line.
fn refusal_kind(refusal: &ManualOrderRefusal) -> &'static str {
    match refusal {
        ManualOrderRefusal::MissingCore => "MissingCore",
        ManualOrderRefusal::MissingSize => "MissingSize",
        ManualOrderRefusal::MarketUnknown => "MarketUnknown",
        ManualOrderRefusal::NoRate => "NoRate",
        ManualOrderRefusal::BelowMinimum { .. } => "BelowMinimum",
        ManualOrderRefusal::MissingStrategy(_) => "MissingStrategy",
        ManualOrderRefusal::CompactMissing { .. } => "CompactMissing",
        ManualOrderRefusal::QuoteMismatch { .. } => "QuoteMismatch",
    }
}
