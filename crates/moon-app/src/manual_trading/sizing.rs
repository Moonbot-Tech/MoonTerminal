//! Manual order sizing and group trade edits.

use super::state::{ManualEdit, ManualTrading, ManualView};
use super::terms::{
    ManualOrderRefusal, ManualOrderTerms, apply_group_exit_edit, core_take_profit_is_visible,
    expected_fill, manual_quote_mismatch, planned_sell_price, update_group_trade_pair,
    usd_to_base_amount,
};
use moon_core::config::{GroupExitSettings, GroupTradeSettings};
use moon_core::feed::ClientSettingsEdit;
use moon_core::market::{MarketQuantityUnit, OrderSizeRules};
use moon_core::session::CoreId;

#[cfg(test)]
mod tests;

impl ManualView<'_> {
    /// Convert a target core's effective USD amount — group-local, or the core's own when the
    /// per-core opt-in is on (display and order must never be able to disagree) — into the unit
    /// the core places an order in ON THIS MARKET.
    ///
    /// ONE rule with two faces, because the wire field is a single `size`: **the core takes the
    /// account's balance currency for that market**, and which currency that is depends on the
    /// market:
    ///
    /// - **Inverse (coin-margined) markets are margined in the COIN**, so the size is `usd / price`
    ///   and `contract_size` does not enter it — measured on the 2026-08-31 QQ run, where a sent
    ///   `50` came back as a $4 990 order (50 SOL) rather than 50 contracts. The contract count is
    ///   how the venue states its LIMITS and how it reports positions, not how it takes an order.
    /// - **Linear and spot markets are margined in the quote currency**, so the size is
    ///   `usd / rate` — dollars on a USDT account. Confirmed against the core's own log on
    ///   2026-09-06: a sent `60` on `VELVETUSDT` was logged by the core as `OrderSize: 60.00$`.
    ///
    /// The unit comes from `MarketDataSource::market_quantity_unit`, the same rule the market's
    /// maximum-order cap uses: a cap stated in USD beside an order sized in contracts is exactly
    /// the disagreement that rule exists to prevent. Its `None` — the market's figures have not
    /// arrived — REFUSES here rather than picking a unit.
    ///
    /// Args:
    ///     core: Core the order will be placed on.
    ///     market: Canonical market name the order is for — the unit depends on it, not just on
    ///         the core.
    ///
    /// Returns:
    ///     The size in the market's own unit and the USD equivalent it came from.
    pub fn manual_order_size_base(
        self,
        core: CoreId,
        market: &str,
        price: f64,
    ) -> Result<(f64, f64), ManualOrderRefusal> {
        let server = self
            .config
            .servers
            .iter()
            .find(|server| server.id == core)
            .ok_or(ManualOrderRefusal::MissingCore)?;
        let usd = self
            .effective_order_size_usd_for_order(&server.group, core)
            .ok_or(ManualOrderRefusal::MissingSize)?;
        self.manual_order_size_base_for_usd(core, market, price, usd)
    }

    /// Resolve an explicit USD equivalent through the manual-order collateral and minimum rules.
    /// Names the missing input or the minimum from this exact market snapshot.
    pub fn manual_order_size_base_for_usd(
        self,
        core: CoreId,
        market: &str,
        price: f64,
        usd: f64,
    ) -> Result<(f64, f64), ManualOrderRefusal> {
        // On a Contracts market `price` is the divisor below, so a caller that cannot name the FILL
        // price gets a size for the price it did name. The pending-order path is the one such
        // caller: its price is a TRIGGER, and the core moves the real entry off it by its own
        // pending spread (`SharedConfig::pending_orders_spread`, shipped at 0.5%), so an
        // inverse-market pending deploys a notional off by that spread. The trigger is still the
        // closest estimate of the entry that exists on this side — the spread and its high-delta
        // rule live in the core — so this approximates rather than guesses.
        let source = self.session.market_source();
        // REFUSES on an unknown unit rather than picking one: guessing here is what sends a whole
        // account's worth of coin as a quantity.
        let rules = source
            .order_size_rules(core, market)
            .ok_or(ManualOrderRefusal::MarketUnknown)?;
        let size =
            ManualTrading::manual_order_collateral_size(core, market, usd, price, rules, || {
                source.currency_usd_rate(core, self.session.core_base(core)?)
            })?;
        Ok((size, usd))
    }

    /// Return the visible USD equivalent for the crosshair label.
    ///
    /// Deliberately does NOT resolve the market's quantity unit, unlike the order path: this runs
    /// on the ChartPanel's per-frame render, and `market_quantity_unit` takes the market-source
    /// lock and reads a snapshot — the class of call `market/source/read.rs` says does not belong
    /// on a frame path. The USD figure is the same either way; only the unit it will be converted
    /// INTO depends on the market, and that conversion happens when an order is actually placed.
    ///
    /// The label can therefore stand while the order path would refuse for a unit it cannot yet
    /// resolve. That is the right way round: a refused order says so in the log, whereas taking a
    /// lock 60 times a second to hide a number would cost every chart frame.
    pub fn prospective_order_usd(self, core: CoreId) -> Option<f64> {
        let server = self
            .config
            .servers
            .iter()
            .find(|server| server.id == core)?;
        let usd = self.effective_order_size_usd_for_order(&server.group, core)?;
        // Same "can this core price anything at all" gate the order path applies, and cheap: a
        // USD-stable base short-circuits inside `currency_usd_rate` before any lock is taken.
        let base = self.session.core_base(core)?;
        self.session
            .market_source()
            .currency_usd_rate(core, base)
            .filter(|rate| rate.is_finite() && *rate > 0.0)
            .map(|_| usd)
    }

    /// The refusals every manual order on `core`'s `market` meets before anything about it is
    /// priced: a market a Compact core did not load, and a known spot quote mismatch.
    ///
    /// One check for every host that places a manual order — the terminal's chart through
    /// [`Self::manual_order_terms`], the Mini App's chart directly — so a phone cannot send what
    /// the desktop refuses. It reads the sessions only, never a window group.
    ///
    /// Returns:
    ///     `Err` naming the refusal for the host to put into words; `Ok(())` when neither applies.
    pub fn manual_order_refusal(
        self,
        core: CoreId,
        market: &str,
    ) -> Result<(), ManualOrderRefusal> {
        // A Compact core loads only its whitelisted markets, and an order for any other is dropped
        // by the core without an answer: refuse it here, where the trader still sees why. The
        // stored mode stands in while a reconnect has reset the Ping's.
        let known_mode = self
            .session
            .store()
            .core(core)
            .and_then(|data| data.sys.extreme_memory_mode);
        if self
            .session
            .market_source()
            .compact_catalog_with(core, known_mode)
            .is_some_and(|own| !own.carries(market))
        {
            return Err(ManualOrderRefusal::CompactMissing {
                core,
                market: market.to_string(),
            });
        }
        let kind = self
            .session
            .core_venues()
            .get(&core)
            .and_then(|venue| venue.resolved())
            .map(|venue| venue.kind);
        let account = self.session.core_base(core);
        let borrowing = self
            .session
            .store()
            .core(core)
            .filter(|data| !data.core_config_stale)
            .and_then(|data| data.core_config.as_ref())
            .map(|config| config.special.auto_margin_borrow);
        let label = self.session.market_source().market_label(core, market);
        if manual_quote_mismatch(kind, account, &label.quote, borrowing) {
            return Err(ManualOrderRefusal::QuoteMismatch {
                core,
                account: account.unwrap_or_default().trim().to_string(),
                market: market.to_string(),
                quote: label.quote,
            });
        }
        Ok(())
    }

    /// Refuse a known spot quote mismatch, or a market a Compact core did not load, before
    /// resolving terms or queuing any order side effects.
    ///
    /// `Err` names the refusal for the owner to put into words on its notification surface — the
    /// words are the owner's, so this logic carries no dictionary. Unknown account or venue identities and
    /// derivatives and enabled/unknown margin borrowing fail open for this guard. The account
    /// belongs to the target core, even when
    /// its market catalog comes from another provider.
    pub fn manual_order_terms(
        self,
        core: CoreId,
        market: &str,
        price: f64,
        short: bool,
        size_base_override: Option<f64>,
    ) -> Result<ManualOrderTerms, ManualOrderRefusal> {
        self.manual_order_refusal(core, market)?;
        self.resolve_manual_order_terms(core, market, price, short, size_base_override)
    }

    /// Resolve the effective exit settings and either the visible USD size or a FireTest override.
    ///
    /// Both `exit` and the size (through [`Self::manual_order_size_base`]) come from the SAME
    /// effective resolver the display uses, gated on the per-core flag: a trader sizing from a
    /// number the order does not use is the worst failure this goal can ship.
    fn resolve_manual_order_terms(
        self,
        core: CoreId,
        market: &str,
        price: f64,
        short: bool,
        size_base_override: Option<f64>,
    ) -> Result<ManualOrderTerms, ManualOrderRefusal> {
        let server = self
            .config
            .servers
            .iter()
            .find(|server| server.id == core)
            .ok_or(ManualOrderRefusal::MissingCore)?;
        let exit = self
            .effective_group_exit_for_order(&server.group, core)
            .ok_or(ManualOrderRefusal::MissingCore)?;
        let (size_base, size_usd) = match size_base_override {
            Some(size) if size.is_finite() && size > 0.0 => (size, None),
            Some(_) => return Err(ManualOrderRefusal::MissingSize),
            None => {
                let (size, usd) = self.manual_order_size_base(core, market, price)?;
                (size, Some(usd))
            }
        };
        let (_, strategy_id) = self.manual_strat_state(core);
        // A selection the retained snapshot cannot resolve is the one case that must not become an
        // order. It happens when the strategy was renamed or deleted on the core, or has simply not
        // arrived yet — and because the order names its strategy explicitly now, letting it through
        // would place a BARE order under the group's TP/SL, which the core is then free to attach
        // its OWN manual strategy to. Refusing is the only reading that cannot lose money quietly.
        if let Some(name) = self.manual_strat_unresolved(core) {
            log::warn!(
                "manual order refused: core={} selects the Manual strategy {name:?}, which is not \
                 in its retained snapshot; nothing sent",
                moon_core::feed::core_label(core)
            );
            return Err(ManualOrderRefusal::MissingStrategy(name.to_string()));
        }
        // The mode with NOTHING selected is not manual trading: there is no strategy to place the
        // order on, so it must behave exactly like the mode being off — the terminal's own exits
        // apply and travel with the order — rather than fall between the two and produce an order
        // with neither a strategy nor a take profit.
        let manual_on = self.manual_strat_active(core).is_some();
        // With the mode off the order goes out under a zero StratID, which the core reads as
        // "whatever my own manual-strategy switch names" — Moonbot's screen or an older build can
        // have left that switch on. `sync_exit` below is what handles it: the exit barrier the
        // order waits behind switches the core's own mode off in the same packet as the exits
        // (`feed::live::client_settings`, `SettingsMutation::NoManualStrategy`), so the order the
        // terminal priced from the group generation is also the one the core prices that way.
        //
        // The visible take profit rides ALONG WITH the order, Moonbot-style, and only where it is
        // the thing that applies: with a manual strategy selected, the core sells at that
        // strategy's own price unless its "ignore the strategy's sell price" checkbox is on. Ask
        // for a target in the other case and the core would have two answers for one order. The
        // core keeps the target as a fixed sell and never re-prices it, so it is measured from
        // where the order is expected to FILL, not from the click: a long clicked above the ask
        // fills at the ask, and a target from the click sat that whole gap further away (reported
        // 2026-11-30).
        let entry = self.manual_expected_fill(core, market, price, short);
        let terminal_owns_sell = !manual_on || self.ignore_strat_sell_price(core).unwrap_or(false);
        // A bare order normally sends NO target at all: the core then prices the sell once, when it
        // places it right after the fill, from the exact average entry and the take profit the
        // barrier just confirmed — and never moves it again, so it is both exact and the order's
        // own. A target from here could only be an estimate of that entry (see `expected_fill`),
        // off by up to a couple of percent on a fast market (BB1 FIGHTUSDT, 2026-12-01).
        // Only a MARKETABLE click: a limit clicked on the resting side fills at its own price, so a
        // target from it is already exact — and it is fixed now, where the core would price the
        // sell from whatever take profit is in force when the limit finally fills.
        let marketable = entry != price;
        let core_prices_sell =
            !manual_on && marketable && self.core_sells_at_visible_take_profit(core, &exit);
        let planned_sell = (terminal_owns_sell && !core_prices_sell)
            .then(|| {
                // The take profit the trader SEES: the manual-strategy overlay while it holds one,
                // the saved generation otherwise.
                let take_profit_pct = self
                    .manual_exit_overlay(core)
                    .and_then(|ms| ms.take_profit_pct)
                    .unwrap_or_else(|| exit.effective_take_profit_pct());
                // The take profit is a move of the PRICE on every core, whatever the core's own
                // "use leverage for TP" says: a trader switching between cores must get the same
                // sell for the same number (decided 2026-12-01).
                planned_sell_price(entry, take_profit_pct, short)
            })
            .flatten();
        Ok(ManualOrderTerms {
            size_base,
            size_usd,
            exit,
            planned_sell,
            sync_exit: !manual_on,
            strategy_id: manual_on.then_some(strategy_id),
        })
    }

    /// Whether the core, left to price a bare order's sell itself, puts it exactly at the visible
    /// take profit from the fill — see [`core_take_profit_is_visible`]. `false` while the core's
    /// configuration is unknown or stale, which keeps the estimated target.
    fn core_sells_at_visible_take_profit(self, core: CoreId, exit: &GroupExitSettings) -> bool {
        let data = self.session.store().core(core);
        let stale = data.is_none_or(|data| data.core_config_stale);
        let rules = data
            .and_then(|data| data.core_config.as_ref())
            .map(|c| (c.manual.use_lev_for_take, c.special.random_price));
        let visible = !stale
            && rules.is_some_and(|(lev, random)| {
                core_take_profit_is_visible(exit.take_profit_mode, lev, random)
            });
        // Which of the conditions decided it: the trader reads a take profit that is not exactly
        // where they set it, and this is the line that says whether the core priced it or why not.
        log::info!(
            "core {} manual order sell priced by the {}: mode={:?} stale={stale} \
             (use_lev_for_take, random_price)={rules:?}",
            moon_core::feed::core_label(core),
            if visible { "core" } else { "terminal" },
            exit.take_profit_mode
        );
        visible
    }

    /// Where a manual order placed at `price` on `core`'s `market` is expected to fill: against
    /// the best ask for a long, the best bid for a short — see [`expected_fill`].
    ///
    /// Public for the Mini App's chart order, which measures its take from the same fill.
    pub fn manual_expected_fill(self, core: CoreId, market: &str, price: f64, short: bool) -> f64 {
        let touch = self
            .session
            .market_source()
            .touch_price(core, market, !short);
        expected_fill(price, short, touch)
    }
}

impl ManualEdit<'_> {
    /// Write one USD-equivalent F1-F6 preset into the group's set, or into the active core's own
    /// set when it keeps one. The zero/non-finite guard rejects a value the order path could not
    /// size from, identically on both routes.
    ///
    /// `active_core` is the group's active trading core.
    pub fn set_order_size_value(
        &mut self,
        group: &str,
        active_core: Option<CoreId>,
        ix: usize,
        value: f64,
    ) {
        if ix >= 6 || !(value.is_finite() && value > 0.0) {
            return;
        }
        if let Some(core) = self.view().manual_write_core(active_core) {
            self.update_core_trade(core, |trade| trade.order_sizes_usd[ix] = value);
            return;
        }
        self.update_group_trade(group, |trade| trade.order_sizes_usd[ix] = value);
    }
}

impl ManualView<'_> {
    /// Return complete visible group exits. A group with no stored row yet reads the exit the
    /// config would make it with (`AppConfig::unstored_group_exit`): the neutral standard, or the
    /// newcomer exit on a fresh profile that has not reached its first core.
    pub fn group_exit_settings(self, group: &str) -> GroupExitSettings {
        self.config
            .group_ref(group)
            .map(|group| group.trade.exit)
            .unwrap_or_else(|| self.config.unstored_group_exit())
    }
}

impl ManualEdit<'_> {
    /// Apply a visible TP/SL/S-slot edit to the generation the toolbar is writing to: the group's,
    /// or the active core's own when it keeps one.
    ///
    /// Both routes write LOCAL config only. The core learns the new generation the way it always
    /// has — `sync_manual_settings` pushes it to the cores that use it, and the order path holds
    /// each order behind its own exit generation — so an edit never depends on the core having
    /// answered first.
    ///
    /// `active_core` is the group's active trading core: the core whose manual-strategy overlay
    /// absorbs the edit, and whose own generation receives it when it keeps one.
    pub fn edit_group_exit(
        &mut self,
        group: &str,
        active_core: Option<CoreId>,
        edit: ClientSettingsEdit,
    ) -> bool {
        // With a manual strategy selected the exits on screen belong to that strategy, not to the
        // saved generation — see `manual_exit_overlay`. Absorbed before any config write so the
        // group's (or the core's own) values are left exactly as the trader saved them.
        if self.edit_manual_exit_overlay(group, active_core, edit) {
            return true;
        }
        let write_core = self.view().manual_write_core(active_core);
        let mut exit = self.view().effective_group_exit(group, write_core).0;
        if !apply_group_exit_edit(&mut exit, edit) {
            return false;
        }
        match write_core {
            Some(core) => self.update_core_trade(core, |trade| trade.exit = exit),
            None => self.update_group_trade(group, |trade| trade.exit = exit),
        }
        true
    }

    /// Apply one group-trade mutation to both live config and an open Settings preview.
    pub(super) fn update_group_trade(
        &mut self,
        group: &str,
        update: impl Fn(&mut GroupTradeSettings),
    ) {
        let live = &mut self.config.group_mut(group).trade;
        let preview = self
            .preview
            .as_mut()
            .map(|preview| &mut preview.group_mut(group).trade);
        update_group_trade_pair(live, preview, update);
        *self.config_dirty = true;
    }
}

impl ManualTrading {
    /// Convert USD into collateral and enforce the venue floor for presets and quote overrides.
    /// The rate lookup runs only for linear/spot collateral; inverse collateral uses price.
    pub fn manual_order_collateral_size(
        core: CoreId,
        market: &str,
        usd: f64,
        price: f64,
        rules: OrderSizeRules,
        account_usd_rate: impl FnOnce() -> Option<f64>,
    ) -> Result<f64, ManualOrderRefusal> {
        if !usd.is_finite() || usd <= 0.0 {
            return Err(ManualOrderRefusal::MissingSize);
        }
        let rate = match rules.unit {
            MarketQuantityUnit::Contracts(_) => Some(price),
            MarketQuantityUnit::Coins => account_usd_rate(),
        };
        let size = usd_to_base_amount(usd, rate).ok_or(ManualOrderRefusal::NoRate)?;
        // Compare in USD for both units: a coin count and a dollar amount are not comparable.
        // A small dollar order can exceed a large minimum coin count after conversion, so testing
        // USD against that raw count would refuse a valid order. An unknown floor never blocks.
        // Rounding up to a known floor would spend more than requested, so refuse instead.
        if let Some(floor) = rules.min_order_usd.filter(|floor| usd < *floor) {
            log::warn!(
                "manual order refused: core={core} market={market} ${usd:.2} is below this \
             market's minimum order value ${floor:.2} ({:?}, wire size {size:.8})",
                rules.unit
            );
            return Err(ManualOrderRefusal::BelowMinimum {
                usd,
                minimum: floor,
            });
        }
        Ok(size)
    }
}
