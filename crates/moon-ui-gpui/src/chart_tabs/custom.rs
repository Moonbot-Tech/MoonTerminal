//! `ChartTabs` coin search and custom multi-coin tabs: multi-selection, creation, renaming,
//! persistence, restoration, and focus-based gating of order-book subscriptions.
//! Extracted from `mod.rs`.

use std::collections::HashSet;
use std::time::Duration;

use gpui::*;
use rust_i18n::t;

use super::common::{CoinPopupHost, LayoutPopupHost};
use super::popup_slot::ChartPopup;
use super::{AddChartStack, CUSTOM_NUM_BASE, ChartTabs, Tab, coin_search};
use crate::Backend;
use crate::persistence::chart_persist::{StackLayoutMode, StackOrientation};
use moon_core::config::ChartBucket;
use moon_core::config::auto_figures::TfId;
use moon_core::feed::ExchangeId;
use moon_core::session::CoreId;

/// A delayed stack notification can update the composition of an existing tab only.
/// The name belongs to the saved spec, including while the tab is detached.
pub(super) fn save_custom_charts(
    backend: &Entity<Backend>,
    group: &str,
    host: &str,
    num: u32,
    bucket: &ChartBucket,
    stack: &Entity<AddChartStack>,
    cx: &mut App,
) {
    let b = backend.read(cx);
    if stack.read(cx).symbolic
        || (b
            .preset_charts
            .get(group)
            .is_some_and(|h| h.named(host).is_some())
            && !super::blocks::stores_coins(b, group, host, num))
    {
        return;
    }
    let Some(spec) = b
        .chart_specs
        .iter()
        .find(|s| s.matches(group, host, num, bucket) && s.custom_coins.is_some())
    else {
        return;
    };
    let panel = stack.read(cx);
    let (coins, anchor, broom) = (
        panel.coins(cx),
        panel.compare_anchor(),
        panel.compare_orderbook_only(),
    );
    if spec.custom_coins.as_deref() != Some(coins.as_slice())
        || spec.compare_anchor != anchor
        || spec.compare_orderbook_only != broom
    {
        super::common::upsert_spec(backend, group, host, num, bucket, cx, |s| {
            s.custom_coins = Some(coins);
            s.compare_anchor = anchor;
            s.compare_orderbook_only = broom;
        });
        super::desktop::mirror_set(backend, group, host, num, bucket, cx);
    }
}

impl ChartTabs {
    /// Switch the coin dropdown to another tab, emptying the field it belongs to.
    ///
    /// The field is cleared because a typed query outranks the tab — a tab pressed under standing
    /// text would highlight a list the user cannot see. Clearing it here rather than letting the
    /// resulting `Change` event decide keeps the two halves of that rule in one place.
    ///
    /// Args:
    ///     tab: The pressed tab.
    ///     window: Window owning the field, needed to rewrite its value.
    ///     cx: ChartTabs context used to repaint.
    pub(super) fn select_coin_tab(
        &mut self,
        tab: crate::controls::coin_search::CoinTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The rule lives with the tabs; see `CoinTab::press_acts` on why "a different tab" is not
        // the same question as "does this press do anything".
        // Trimmed, exactly as `coin_results` decides: a field holding only spaces is already
        // showing the open tab's list, so pressing that tab has nothing to undo.
        let field = &mut self.coin_search;
        let query = field.input.read(cx).value();
        if !tab.press_acts(field.tab, query.trim().is_empty()) {
            return;
        }
        field.tab = tab;
        if !query.is_empty() {
            field
                .input
                .update(cx, |input, c| input.set_value("", window, c));
        }
        cx.notify();
    }

    /// Take one dropdown row's market out of its core's favourites.
    ///
    /// ABSOLUTE, not a toggle: the row says the market is marked, so the press means "not marked"
    /// — and a toggle resolved later, against a list the core may already have changed, would put
    /// back what the reader asked to remove. Same rule as the ban row's lift beside it.
    ///
    /// The row does not disappear on the press: the list shows what the cores hold, and a core
    /// holds the list until it echoes the change back. Answering faster would mean answering from
    /// our own intent rather than from the core.
    ///
    /// Args:
    ///     core: Core holding the list.
    ///     coin: The core's own `market_currency`, which is what its favourites list is keyed by.
    ///     cx: ChartTabs context used to command the backend and repaint.
    pub(super) fn unmark_favorite(&mut self, core: CoreId, coin: String, cx: &mut Context<Self>) {
        let group = self.group.clone();
        self.backend.update(cx, |b, bcx| {
            // Re-validated against the LIVE workspace, exactly as the lift beside it: the popup can
            // stand open while an Auto workspace moves the core out of this group's scope.
            if !b.workspace_action_allows_core(Some(&group), core) {
                log::warn!(
                    "chart tabs: unmarking {coin} at {} refused, the workspace no longer exposes it",
                    moon_core::feed::core_label(core)
                );
                return;
            }
            b.set_fav_market(core, &coin, false);
            bcx.notify();
        });
        cx.notify();
    }

    /// Lift the temporary ban one dropdown row is showing.
    ///
    /// The market is the CORE's own spelling, taken from the row it listed — see
    /// `coin_menu::temp_ban_symbol` on why a coin name cannot stand in for it.
    ///
    /// The row does not disappear on the press: the list shows what the cores hold, and a core
    /// holds the ban until it echoes the lift back. Answering faster would mean answering from our
    /// own intent rather than from the core, which is how a list starts disagreeing with the chart.
    ///
    /// Args:
    ///     core: Core holding the ban.
    ///     market: Market as that core lists it.
    ///     cx: ChartTabs context used to command the backend and repaint.
    pub(super) fn lift_temp_ban(&mut self, core: CoreId, market: String, cx: &mut Context<Self>) {
        let group = self.group.clone();
        self.backend.update(cx, |b, bcx| {
            // Re-validated against the LIVE workspace, exactly as the coin menu and the chart's own
            // button do: the popup can stand open while an Auto workspace moves the core out of
            // this group's scope. The row's own button is disabled in that case, so reaching this
            // is the race rather than the ordinary path — and it is logged rather than dropped,
            // because a press that answers nothing leaves the reader with nowhere to look.
            if !b.workspace_action_allows_core(Some(&group), core) {
                log::warn!(
                    "chart tabs: lifting the temp ban on {market} at {} refused, the workspace no longer exposes it",
                    moon_core::feed::core_label(core)
                );
                return;
            }
            if let Err(err) = b.session.set_temp_ban(core, market.clone(), None) {
                log::warn!(
                    "chart tabs: lifting the temp ban on {market} at {} failed: {err:#}",
                    moon_core::feed::core_label(core)
                );
            }
            // The Backend, not only this strip: the chart's own lock draws the same ban.
            bcx.notify();
        });
        cx.notify();
    }

    /// Open the selected coin on the ACTIVE tab: Main → fullscreen chart; Add/Custom → its stack.
    pub(super) fn open_coin_on_active(
        &mut self,
        core: CoreId,
        market: String,
        cx: &mut Context<Self>,
    ) {
        self.choose_coin(core, &market, cx);
        match self.active.clone() {
            Tab::Main => self.main.update(cx, |m, c| {
                m.open_or_focus(core, market, crate::backend::ChartHistoryScope::Default, c)
            }),
            Tab::Add(..) | Tab::Custom(..) => {
                if let Some(panel) = self.active_stack() {
                    panel.update(cx, |p, c| {
                        p.add_coin(core, &market, coin_search::MANUAL_COIN_TTL_MS, c)
                    });
                }
            }
        }
        self.sync_main_chart_target(cx);
        cx.notify();
    }

    /// Toggle a coin through its dropdown checkbox, accumulating a selection for Open in new tab.
    /// Selection survives query changes, so BTC and ETH can be selected in separate searches.
    pub(super) fn toggle_coin_selected(
        &mut self,
        core: CoreId,
        market: String,
        cx: &mut Context<Self>,
    ) {
        let key = (core, market);
        if let Some(at) = self.coin_selected.iter().position(|ticked| *ticked == key) {
            self.coin_selected.remove(at);
        } else {
            self.coin_selected.push(key);
        }
        cx.notify();
    }

    /// Create a custom tab from selected coins that remain within the active search scope.
    ///
    /// Its charts start pinned in horizontal orientation, focus moves to the new tab, and its
    /// tickers, name, and layout are persisted.
    ///
    /// Args:
    ///     cx: ChartTabs context used to prune the selection, build the tab, and persist it.
    ///
    /// Returns:
    ///     Nothing; an empty in-scope selection leaves the tab set unchanged.
    pub(super) fn open_selected_in_new_tab(&mut self, cx: &mut Context<Self>) {
        // Backstop the scope prune at the moment of use: the accumulated selection outlives any
        // number of rail moves, and a tab must never be built from a core the search no longer
        // covers.
        let scope_core = super::auto_workspace_chart_core(self.backend.read(cx), &self.group);
        super::prune_coin_selection_to_scope(&mut self.coin_selected, scope_core);
        if self.coin_selected.is_empty() {
            return;
        }
        let coins = std::mem::take(&mut self.coin_selected);
        let Some(num) = self.issue_custom(cx) else {
            return;
        };
        self.add_set(num, &ChartBucket::Shared, cx);
        let label = t!("chart.tab.custom", n = num - CUSTOM_NUM_BASE + 1).to_string();
        let bucket = ChartBucket::Shared;
        let stack = cx.new(|_| {
            AddChartStack::new(
                self.backend.clone(),
                self.group.clone(),
                num,
                self.epoch,
                self.theme.clone(),
            )
        });
        // Custom tabs default to horizontal orientation and do not retain empty slots.
        stack.update(cx, |s, c| {
            s.set_hold_vacated(false);
            s.set_orientation(Some(StackOrientation::Horizontal), c);
        });
        for (core, market) in &coins {
            stack.update(cx, |s, c| {
                s.add_coin(*core, market, coin_search::MANUAL_COIN_TTL_MS, c)
            });
            // The bulk path does not pass through `open_coin_on_active`, so it records its own
            // recents; without this, coins opened here would never appear in the suggestion list.
            self.backend
                .update(cx, |b, _| b.push_recent_coin(*core, market));
        }
        // Pin charts immediately to protect them from TTL closure.
        stack.update(cx, |s, c| s.pin_all(c));
        self.watch_custom_stack(num, &bucket, &stack, cx);
        self.custom.push((num, bucket.clone(), stack));
        self.active = Tab::Custom(num, bucket.clone());
        self.persist_custom(cx, num, &bucket, coins, label);
        // Clear the field and popup; the selection went into the tab.
        self.close_chart_popup(ChartPopup::Coin, cx);
        self.sync_inactive_chart_visibility(cx);
        self.refresh_orderbook_gates(cx);
        self.sync_main_chart_target(cx);
        cx.notify();
    }

    /// Handle a detection right-click by opening the coin in a NEW custom comparison tab.
    /// The detection coin is the anchor; the SAME coin (exact market name) is added from other
    /// group cores without duplicate exchanges, deduplicating by the core's market-data provider
    /// as the screener does and taking the first core in session order. The tab receives the coin
    /// name, horizontal orientation (the only orientation supporting comparison), an anchor lock,
    /// and broom mode, so neighbors show only their order books. Right-clicking the same coin again
    /// focuses the tab already showing the clicked chart instead of creating a duplicate; see
    /// [`Self::coin_tab`].
    /// Compare two charts: the one a click came FROM, and the one it asked for.
    ///
    /// Two shapes, and which one applies is the difference between "start comparing" and "keep
    /// comparing":
    ///
    /// - already on a custom tab holding the anchor — the case of clicking a second venue in a
    ///   comparison just opened — the target joins THAT tab. A second tab for the same coin would
    ///   split the comparison in half, which is the opposite of what the click asked for.
    /// - otherwise a tab is created holding exactly the two: the anchor first, since it is the
    ///   chart the reader was looking at, and the target beside it.
    ///
    /// Deliberately NOT `open_compare_tab`'s "every core on every exchange": an arbitrage click
    /// names ONE venue, and answering it with a dozen charts is answering a question nobody asked.
    pub(super) fn open_compare_with(
        &mut self,
        anchor: (CoreId, String),
        target: (CoreId, String),
        cx: &mut Context<Self>,
    ) {
        if self.compare_tab_holds(&anchor, cx) {
            self.open_coin_on_active(target.0, target.1.clone(), cx);
            // Pinned, like every other chart on the tab: `create_compare_tab` pins the pair it
            // opens with and restoring the tab pins everything it loads, so a chart arriving
            // through the coin path — which adds on the TTL the detect feed needs — would be the
            // one chart on a comparison showing an unpinned marker and sorting below its neighbors.
            if let Some(panel) = self.active_stack() {
                panel.update(cx, |s, c| s.pin_coin(target.0, &target.1, c));
            }
            return;
        }
        self.open_compare_pair(anchor, target, cx);
    }

    /// Whether the ACTIVE tab is a custom one already showing this chart.
    ///
    /// KNOWN LIMIT: a comparison DETACHED into its own window is not this tab, so a venue clicked
    /// there opens a new comparison in the strip instead of joining the window the click came from.
    /// Routing it back would need the press to name the window it happened in — the request carries
    /// only the anchor chart, and a detached window holding the same market is not proof the click
    /// was made there.
    fn compare_tab_holds(&self, anchor: &(CoreId, String), cx: &App) -> bool {
        if !self.active_is_custom() {
            return false;
        }
        let Some(panel) = self.active_stack() else {
            return false;
        };
        panel
            .read(cx)
            .coins(cx)
            .iter()
            .any(|(core, market)| *core == anchor.0 && market == &anchor.1)
    }

    /// Create a comparison tab holding exactly two charts.
    fn open_compare_pair(
        &mut self,
        anchor: (CoreId, String),
        target: (CoreId, String),
        cx: &mut Context<Self>,
    ) {
        let label = self
            .backend
            .read(cx)
            .session
            .market_source()
            .market_label(anchor.0, &anchor.1)
            .display_coin()
            .to_string();
        // The anchor first: it is the chart the reader was already looking at, so it keeps the
        // left-hand place and the lock.
        let coins = vec![anchor.clone(), target];
        // NO broom: this comparison is two charts the reader named, and hiding the second one's
        // plot behind its order book would answer with less than was asked for. The other way in —
        // "show me this coin everywhere" — keeps it, because a dozen full charts is unreadable.
        self.create_compare_tab(label, coins, anchor, false, cx);
    }

    pub(super) fn open_compare_tab(
        &mut self,
        core: CoreId,
        market: String,
        cx: &mut Context<Self>,
    ) {
        // The tab is named after the coin as the CORE names it, so a Hyperliquid spot index does
        // not become a tab called `@156`. The DISPLAY spelling, without a contract tail: a tab is
        // per coin, and its charts may well be several expiries of it.
        let label = self
            .backend
            .read(cx)
            .session
            .market_source()
            .market_label(core, &market)
            .display_coin()
            .to_string();
        let clicked = (core, market);
        // Shown as it stands, so it has to hold the clicked chart itself.
        if let Some((n, b, stack)) = self.coin_tab(&label, &clicked, cx)
            && stack.read(cx).coins(cx).contains(&clicked)
        {
            self.show_custom_tab(n, b, cx);
            return;
        }
        let coins = self.coins_across_exchanges(clicked.0, &clicked.1, None, cx);
        self.create_compare_tab(label, coins, clicked, true, cx);
    }

    /// Open a coin on the exchanges a Screener click's setting names, the clicked chart first.
    ///
    /// The same tab [`Self::open_compare_tab`] builds, with two differences that follow from the
    /// click naming WHAT to open rather than just a coin:
    ///
    /// - nothing left but the clicked chart — the coin trades on no other of those exchanges, or
    ///   their cores are outside this group — opens it on Main, as a plain click does;
    /// - a tab already open for the coin is brought to exactly these charts. It may have been
    ///   built before the setting was changed, and showing it as it stands would answer the click
    ///   with the old choice. Which tab counts as the coin's is [`Self::coin_tab`]'s to say.
    ///
    /// Args:
    ///     core: Core of the clicked row.
    ///     market: Its canonical market.
    ///     exchanges: Where to look for the coin beside the clicked exchange.
    ///     tf: The clicked chart's timeframe, for the coin that opens on Main. A comparison keeps
    ///         the timeframe of its tab.
    ///     cx: ChartTabs context.
    pub(super) fn open_on_exchanges(
        &mut self,
        core: CoreId,
        market: String,
        exchanges: &HashSet<ExchangeId>,
        tf: Option<TfId>,
        cx: &mut Context<Self>,
    ) {
        let coins = self.coins_across_exchanges(core, &market, Some(exchanges), cx);
        if coins.len() < 2 {
            self.backend
                .update(cx, |b, _| b.open_on_main_at((core, market), tf));
            // Drained here, not left for the next pass of the Backend observer: this runs inside
            // that pass, which signs off with the request already in its signature.
            self.handle_open_request(true, cx);
            return;
        }
        let anchor = (core, market);
        let label = self
            .backend
            .read(cx)
            .session
            .market_source()
            .market_label(anchor.0, &anchor.1)
            .display_coin()
            .to_string();
        let Some((num, bucket, stack)) = self.coin_tab(&label, &anchor, cx) else {
            self.create_compare_tab(label, coins, anchor, true, cx);
            self.reveal_after_click(cx);
            return;
        };
        stack.update(cx, |s, c| {
            // The reader's own broom choice stands while the tab is still a comparison.
            let broom = s.compare_anchor().is_none() || s.compare_orderbook_only();
            if !same_charts(&s.coins(c), &coins) {
                s.close_all_panes(c);
                for (core, market) in &coins {
                    s.add_coin(*core, market, coin_search::MANUAL_COIN_TTL_MS, c);
                }
                s.pin_all(c);
            }
            // The clicked chart leads: hotkeys address the anchor.
            s.lead_compare(anchor, broom, c);
            c.notify();
        });
        self.show_custom_tab(num, bucket, cx);
        self.reveal_after_click(cx);
    }

    /// Reveal the receiving strip in its own dock without changing another window's active tab.
    pub(super) fn reveal_after_click(&self, cx: &mut Context<Self>) {
        self.backend.update(cx, |b, bcx| {
            if let Some(host) = b.preset_windows.live.get(&self.window_handle.window_id()) {
                crate::window::preset_window::reveal(host.handle, self.host.clone(), false, bcx);
            } else {
                b.request_chart_tabs_after_main_open(&self.group);
            }
            bcx.notify();
        });
    }

    /// The open tab that is this coin's: it bears the coin's name and holds no other coin. A tab
    /// that merely bears the name and holds other coins is the reader's own set, neither shown nor
    /// touched by a click on the coin. One already holding the clicked chart comes first.
    ///
    /// Args:
    ///     label: The coin's display name.
    ///     clicked: The chart the click named.
    ///     cx: Application context used to read the tabs and the market labels.
    ///
    /// Returns:
    ///     The tab; it may lack the clicked chart, or hold no chart at all.
    fn coin_tab(
        &self,
        label: &str,
        clicked: &(CoreId, String),
        cx: &App,
    ) -> Option<(u32, ChartBucket, Entity<AddChartStack>)> {
        let ms = self.backend.read(cx).session.market_source();
        let wanted = ms.market_label(clicked.0, &clicked.1).identity();
        let key = moon_core::symbol::coin_match_key(label);
        self.custom
            .iter()
            .filter(|(n, bucket, _)| {
                moon_core::symbol::coin_match_key(&self.add_label(*n, bucket, cx)) == key
            })
            .filter_map(|tab| {
                let held = tab.2.read(cx).coins(cx);
                held.iter()
                    .all(|(c, m)| ms.market_label(*c, m).identity() == wanted)
                    .then(|| (!held.contains(clicked), tab))
            })
            .min_by_key(|(lacks_clicked, _)| *lacks_clicked)
            .map(|(_, tab)| tab.clone())
    }

    /// A fixed Main redirects ordinary requests to a single-market tab, never a comparison.
    pub(super) fn open_single(
        &mut self,
        core: CoreId,
        market: String,
        history: crate::backend::ChartHistoryScope,
        cx: &mut Context<Self>,
    ) -> Option<FocusHandle> {
        let target = (core, market);
        let existing = self
            .custom
            .iter()
            .find(|(num, _, stack)| {
                super::blocks::stores_coins(self.backend.read(cx), &self.group, &self.host, *num)
                    && stack.read(cx).compare_anchor().is_none()
                    && stack.read(cx).coins(cx).as_slice() == std::slice::from_ref(&target)
            })
            .cloned();
        let (num, bucket, stack) = match existing {
            Some(tab) => tab,
            None => self.ordinary_tab(vec![target.clone()], cx)?,
        };
        let panel = stack
            .read(cx)
            .chart_panels()
            .find(|panel| panel.read(cx).active_target().as_ref() == Some(&target))?
            .clone();
        panel.update(cx, |p, c| p.apply_history_scope(core, target.1, history, c));
        self.show_custom_tab(num, bucket, cx);
        Some(panel.read(cx).focus_handle(cx))
    }

    /// Keep displaced charts in a normal pinned tab without changing the preset or focus.
    pub(super) fn ordinary_tab(
        &mut self,
        coins: Vec<(CoreId, String)>,
        cx: &mut Context<Self>,
    ) -> Option<(u32, ChartBucket, Entity<AddChartStack>)> {
        let num = self.issue_custom(cx)?;
        let bucket = ChartBucket::Shared;
        let stack = self.restored_add_stack(num, bucket.clone(), cx);
        stack.update(cx, |s, c| {
            s.set_hold_vacated(false);
            s.set_orientation(Some(StackOrientation::Horizontal), c);
            for (core, market) in &coins {
                s.add_coin(*core, market, coin_search::MANUAL_COIN_TTL_MS, c);
            }
            s.pin_all(c);
        });
        let label = t!("chart.tab.custom", n = num - CUSTOM_NUM_BASE + 1).to_string();
        self.persist_custom(cx, num, &bucket, coins, label);
        self.watch_custom_stack(num, &bucket, &stack, cx);
        let tab = (num, bucket, stack);
        self.custom.push(tab.clone());
        self.refresh_orderbook_gates(cx);
        Some(tab)
    }

    /// Make a custom tab the active one and bring everything that follows the active tab along.
    fn show_custom_tab(&mut self, num: u32, bucket: ChartBucket, cx: &mut Context<Self>) {
        self.active = Tab::Custom(num, bucket);
        self.sync_inactive_chart_visibility(cx);
        self.refresh_orderbook_gates(cx);
        self.sync_main_chart_target(cx);
        cx.notify();
    }

    /// The clicked chart, then the same coin on this group's other exchanges, one core each.
    ///
    /// Args:
    ///     core: Core the coin was named on.
    ///     market: Its canonical market there.
    ///     only: The exchanges to look on beside the clicked one, or `None` for every exchange.
    ///     cx: Application context used to read the sessions and their catalogs.
    fn coins_across_exchanges(
        &self,
        core: CoreId,
        market: &str,
        only: Option<&HashSet<ExchangeId>>,
        cx: &App,
    ) -> Vec<(CoreId, String)> {
        // Collect the same COIN from other group cores, at most one core per exchange; the anchor
        // provider is already taken. Skip cores without a provider (no market snapshot), because
        // their coin availability cannot be checked.
        //
        // By identity rather than by an identical market NAME, which is what this used to require:
        // exchanges spell one coin `1000BONKUSDT`, `1kBONK`, `BONK_USDT` and `BONK-USDT-SWAP`, so
        // the name test quietly limited the comparison to venues that happened to agree. The
        // identity is the core's own (`MarketLabel::canonic`), and the market chosen on each core
        // is the shared rule's — the perpetual over an expiry, the anchor's quote currency first,
        // which is what keeps a BTC comparison from opening ten Bybit expiries.
        let b = self.backend.read(cx);
        let ms = b.session.market_source();
        let venues = b.session.core_venues();
        let anchor = ms.market_label(core, market);
        // The identity is BOTH the query and the filter: a catalog search matches the literal
        // text, and only `canonic` is spelled the same way on every exchange.
        let wanted = anchor.identity();
        // Keyed by the core the market's tape comes FROM: in a Compact-only group split
        // between its cores every member is its own catalog provider, yet one market has one
        // owner, so keying by `provider_of` opened the same coin once per member.
        let mut used = HashSet::new();
        used.insert(ms.provider_of_market(core, market));
        let mut out = vec![(core, market.to_string())];
        for s in b
            .session
            .sessions()
            .iter()
            .filter(|s| s.group == self.group)
            .filter(|s| b.core_displayed_in_group(&self.group, s.id))
            .filter(|s| {
                only.is_none_or(|ids| venues.get(&s.id).is_some_and(|v| ids.contains(&v.id)))
            })
        {
            if s.id == core {
                continue;
            }
            if ms.provider_of(s.id).is_none() {
                continue;
            }
            let labelled = ms.labelled_search(s.id, &wanted, coin_search::COIN_MATCH_LIMIT);
            if let Some(found) =
                moon_core::market::pick_market_for_identity(&labelled, &wanted, &anchor.quote)
            {
                let source = ms.provider_of_market(s.id, found);
                if source.is_some() && used.insert(source) {
                    out.push((s.id, found.to_string()));
                }
            }
        }
        out
    }

    /// Build the tab itself: a horizontal stack of `coins`, locked onto `anchor`.
    ///
    /// Shared by both ways in — "compare this coin everywhere" and "compare these two" — because
    /// the tab they produce is the same thing; the difference is which charts it holds and whether
    /// the neighbours are broomed down to their order books.
    fn create_compare_tab(
        &mut self,
        label: String,
        coins: Vec<(CoreId, String)>,
        anchor: (CoreId, String),
        broom: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(num) = self.issue_custom(cx) else {
            return;
        };
        self.add_set(num, &ChartBucket::Shared, cx);
        let bucket = ChartBucket::Shared;
        let stack = cx.new(|_| {
            AddChartStack::new(
                self.backend.clone(),
                self.group.clone(),
                num,
                self.epoch,
                self.theme.clone(),
            )
        });
        stack.update(cx, |s, c| {
            s.set_hold_vacated(false);
            s.set_orientation(Some(StackOrientation::Horizontal), c);
            // The anchor is added first, so it is already on the left.
            for (core, market) in &coins {
                s.add_coin(*core, market, coin_search::MANUAL_COIN_TTL_MS, c);
            }
            s.pin_all(c);
            s.restore_compare(Some(anchor.clone()), broom, c);
        });
        self.watch_custom_stack(num, &bucket, &stack, cx);
        self.custom.push((num, bucket.clone(), stack));
        self.persist_custom(cx, num, &bucket, coins, label);
        self.upsert_spec(cx, num, &bucket, move |s| {
            s.compare_anchor = Some(anchor);
            s.compare_orderbook_only = broom;
        });
        self.show_custom_tab(num, bucket, cx);
    }

    /// Rename the active custom tab from the ⚙ popup's name field and persist the change.
    pub(super) fn rename_active_custom(&mut self, name: String, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        if let Tab::Custom(n, b) = self.active.clone() {
            crate::problem_report::work::remember_settings(self.backend.read(cx), cx);
            self.upsert_spec(cx, n, &b, move |s| s.custom_label = Some(name));
            super::desktop::mirror_set(&self.backend, &self.group, &self.host, n, &b, cx);
            crate::problem_report::work::remember_settings(self.backend.read(cx), cx);
            cx.notify();
        }
    }

    /// Write a custom-tab spec (tickers, name, and horizontal orientation) to `charts.json`.
    fn persist_custom(
        &self,
        cx: &mut Context<Self>,
        num: u32,
        bucket: &ChartBucket,
        coins: Vec<(CoreId, String)>,
        label: String,
    ) {
        crate::problem_report::work::remember_settings(self.backend.read(cx), cx);
        self.upsert_spec(cx, num, bucket, move |s| {
            s.custom_coins = Some(coins);
            s.custom_label = Some(label);
            if s.layout_orientation.is_none() {
                s.layout_orientation = Some(StackOrientation::Horizontal);
            }
        });
        crate::problem_report::work::remember_settings(self.backend.read(cx), cx);
    }

    /// Docked loans retain their address. A held window cannot claim a docked
    /// tab of the same number.
    pub(super) fn stack_origin<'a>(&'a self, n: u32, bucket: &ChartBucket, cx: &'a App) -> &'a str {
        self.add
            .iter()
            .chain(&self.custom)
            .find(|(num, b, _)| *num == n && b == bucket)
            .map_or(&self.host, |(_, _, stack)| &stack.read(cx).origin_host)
    }

    /// A delayed close callback must not remove a record already returned to its owner.
    pub(super) fn remove_custom_spec(&self, n: u32, bucket: &ChartBucket, cx: &mut Context<Self>) {
        let Some((_, _, stack)) = self
            .custom
            .iter()
            .find(|(num, b, _)| *num == n && b == bucket)
        else {
            return;
        };
        let origin = stack.read(cx).origin_host.clone();
        self.backend.update(cx, |b, bcx| {
            crate::problem_report::work::remember_settings(b, bcx);
            let before = b.chart_specs.len();
            b.chart_specs.retain(|s| {
                !(s.matches(&self.group, &origin, n, bucket) && s.custom_coins.is_some())
            });
            crate::problem_report::work::remember_settings(b, bcx);
            if b.chart_specs.len() != before {
                b.chart_specs_dirty = true;
            }
        });
    }

    /// Bind a newly created stack to its permanent address.
    pub(super) fn watch_custom_stack(
        &self,
        num: u32,
        bucket: &ChartBucket,
        stack: &Entity<AddChartStack>,
        cx: &mut Context<Self>,
    ) {
        stack.update(cx, |s, _| s.origin_host.clone_from(&self.host));
        self.observe_set(num, bucket, stack, cx);
    }

    /// A stack has one strip observer. Its window handles edits until it is pinned back.
    pub(super) fn observe_set(
        &self,
        num: u32,
        bucket: &ChartBucket,
        stack: &Entity<AddChartStack>,
        cx: &mut Context<Self>,
    ) {
        let origin = stack.read(cx).origin_host.clone();
        self.backend.update(cx, |b, _| {
            let hosts = b.preset_charts.entry(self.group.clone()).or_default();
            hosts.track_set(&origin, num, bucket, stack);
        });
        let bk = bucket.clone();
        let observer = cx.observe(stack, move |this, stack, cx| {
            if this.add_stack(num, &bk).as_ref() == Some(&stack) {
                save_custom_charts(&this.backend, &this.group, &origin, num, &bk, &stack, cx);
            }
            this.sync_active_stack(stack, cx);
        });
        stack.update(cx, |s, _| s.strip_observer = Some(observer));
    }

    /// After startup Main may lend screen space to a saved set with no live or parked owner.
    pub(super) fn restore_absent_sets(&mut self, cx: &mut Context<Self>) {
        if !self.owns_main(cx) {
            return;
        }
        let count = self.custom.len();
        self.restore_sets(None, true, cx);
        if count != self.custom.len() {
            self.select_available();
            self.sync_inactive_chart_visibility(cx);
            self.sync_main_chart_target(cx);
            cx.notify();
        }
    }

    /// Restore custom tabs from `charts.json` specs containing `custom_coins`: create each stack,
    /// load and pin its tickers, and apply its layout, orientation, scale, and name. Restore into
    /// the strip rather than a window.
    pub(super) fn restore_custom_tabs(&mut self, cx: &mut Context<Self>) {
        self.restore_selected_custom(None, cx);
    }

    /// Presets can reopen a missing custom tab only from this profile's own saved inputs.
    pub(super) fn restore_selected_custom(
        &mut self,
        only: Option<(u32, ChartBucket)>,
        cx: &mut Context<Self>,
    ) {
        self.restore_sets(only, false, cx);
    }

    /// Check parked strips and stacks in transit before constructing any panel from disk.
    fn restore_sets(
        &mut self,
        only: Option<(u32, ChartBucket)>,
        absent: bool,
        cx: &mut Context<Self>,
    ) {
        #[allow(clippy::type_complexity)]
        let specs: Vec<(
            String,
            bool,
            u32,
            ChartBucket,
            Vec<(CoreId, String)>,
            Option<f32>,
            (Option<StackLayoutMode>, Option<u16>, Option<u16>),
            Option<StackOrientation>,
            Option<bool>,
            Option<bool>,
            Option<bool>,
            Option<(CoreId, String)>,
            bool,
            Option<crate::persistence::chart_persist::PriceAxisPos>,
            Option<bool>,
            Option<bool>,
            Option<bool>,
            Option<moon_core::market::CandleViewCfg>,
            Option<moon_core::config::ChartGraphicsCfg>,
            Option<moon_core::config::ChartLabelsCfg>,
            Option<bool>,
            (Option<bool>, Option<bool>),
            (Option<u8>, Option<bool>, Option<u16>),
        )> = {
            let b = self.backend.read(cx);
            let hosts = b.preset_charts.get(&self.group);
            b.chart_specs
                .iter()
                .filter(|s| {
                    s.group == self.group
                        && if absent {
                            s.host != self.host
                                && hosts.is_some_and(|h| !h.owns_strip(&s.host))
                                && !super::desktop::parked_copy(b, &self.group, &s.host, s.num)
                        } else {
                            s.host == self.host
                        }
                        && !hosts.is_some_and(|h| h.has_set(&s.host, s.num, &s.bucket()))
                        && s.detached.is_none()
                        && !crate::shell::presets::windows::held_chart(
                            b,
                            &self.group,
                            &s.host,
                            s.num,
                            &s.bucket(),
                        )
                        && self.add_stack(s.num, &s.bucket()).is_none()
                        && only
                            .as_ref()
                            .is_none_or(|(n, b)| s.num == *n && s.bucket() == *b)
                })
                .filter_map(|s| {
                    s.custom_coins.as_ref().map(|coins| {
                        let symbolic =
                            !absent && !super::blocks::stores_coins(b, &self.group, &s.host, s.num);
                        (
                            s.host.clone(),
                            symbolic,
                            s.num,
                            s.bucket(),
                            if symbolic { Vec::new() } else { coins.clone() },
                            s.scale,
                            (s.layout_mode, s.layout_height_fit, s.layout_height_scroll),
                            s.layout_orientation,
                            s.orderbook_enabled,
                            s.show_zone,
                            s.auto_pin,
                            if symbolic {
                                None
                            } else {
                                s.compare_anchor.clone()
                            },
                            !symbolic && s.compare_orderbook_only,
                            s.price_axis_pos,
                            s.time_axis_visible,
                            s.line_labels,
                            s.cursor_labels,
                            s.candle_view,
                            s.chart_graphics,
                            s.chart_labels.clone(),
                            s.arrival_flash,
                            (s.arrival_core_color, s.arrival_hold),
                            (s.layout_columns, s.layout_columns_exact, s.layout_min_slot),
                        )
                    })
                })
                .collect()
        };
        for (
            origin,
            symbolic,
            num,
            bucket,
            coins,
            scale,
            layout,
            orientation,
            ob,
            sz,
            ap,
            anchor,
            broom,
            axis_pos,
            time_axis,
            line_labels,
            cursor_labels,
            candle_view,
            chart_graphics,
            chart_labels,
            arrival_flash,
            arrival_frame,
            grid,
        ) in specs
        {
            let stack = cx.new(|_| {
                AddChartStack::new(
                    self.backend.clone(),
                    self.group.clone(),
                    num,
                    self.epoch,
                    self.theme.clone(),
                )
            });
            stack.update(cx, |s, c| {
                s.origin_host = origin;
                s.symbolic = symbolic;
                s.set_hold_vacated(false);
                s.set_orientation(Some(orientation.unwrap_or(StackOrientation::Horizontal)), c);
                if scale.is_some() {
                    s.set_scale(scale, c);
                }
                s.set_layout(layout.0, layout.1, layout.2, c);
                if let Some(v) = ob {
                    s.set_orderbook_enabled(Some(v), c);
                }
                if let Some(v) = sz {
                    s.set_show_zone(Some(v), c);
                }
                if let Some(v) = ap {
                    s.set_auto_pin(Some(v), c);
                }
                if axis_pos.is_some() {
                    s.set_price_axis_pos(axis_pos, c);
                }
                if time_axis.is_some() {
                    s.set_time_axis_visible(time_axis, c);
                }
                if line_labels.is_some() {
                    s.set_line_labels(line_labels, c);
                }
                if cursor_labels.is_some() {
                    s.set_cursor_labels(cursor_labels, c);
                }
                if candle_view.is_some() {
                    s.set_candle_view(candle_view, c);
                }
                if chart_graphics.is_some() {
                    s.set_chart_graphics(chart_graphics, c);
                }
                if chart_labels.is_some() {
                    s.set_chart_labels(chart_labels, c);
                }
                // Before the coins go in: each of them arrives, and an arrival is what flashes.
                if arrival_flash.is_some() {
                    s.set_arrival_flash(arrival_flash, c);
                }
                if arrival_frame.0.is_some() || arrival_frame.1.is_some() {
                    s.set_arrival_frame(arrival_frame.0, arrival_frame.1, c);
                }
                if grid.0.is_some() || grid.1.is_some() || grid.2.is_some() {
                    s.set_layout_columns(grid.0, grid.1, grid.2, c);
                }
                for (core, market) in &coins {
                    s.add_coin(*core, market, coin_search::MANUAL_COIN_TTL_MS, c);
                }
                s.pin_all(c);
            });
            // Restore comparison mode (anchor plus broom) after loading the tickers.
            if anchor.is_some() || broom {
                stack.update(cx, |s, c| s.restore_compare(anchor.clone(), broom, c));
            }
            self.observe_set(num, &bucket, &stack, cx);
            self.custom.push((num, bucket, stack));
        }
        if !self.custom.is_empty() {
            self.refresh_orderbook_gates(cx);
        }
    }

    /// Update custom-tab order-book gates from focus. Resume the active tab immediately; suspend
    /// inactive tabs remaining in the strip after five seconds if focus does not return.
    /// A timer must not keep an old window's set alive and block its immediate replacement.
    pub(super) fn refresh_orderbook_gates(&mut self, cx: &mut Context<Self>) {
        for (num, bucket, stack) in &self.custom {
            let n = *num;
            let tab = Tab::Custom(n, bucket.clone());
            if self.active == tab {
                // Returning to the tab cancels the pending timer and resubscribes immediately.
                *self.custom_gate_gen.entry(n).or_insert(0) += 1;
                stack.update(cx, |s, c| s.set_orderbook_suspended(false, c));
            } else {
                // Leaving the tab starts a five-second unsubscribe timer; the latest generation
                // wins.
                let want_gen = {
                    let e = self.custom_gate_gen.entry(n).or_insert(0);
                    *e += 1;
                    *e
                };
                let id = stack.entity_id();
                cx.spawn(async move |this, cx| {
                    let executor = cx.update(|cx| cx.background_executor().clone());
                    executor.timer(Duration::from_secs(5)).await;
                    cx.update(|cx| {
                        this.update(cx, |this, cx| {
                            if this.custom_gate_gen.get(&n) == Some(&want_gen)
                                && this.active != tab
                                && let Some((_, _, stack)) = this
                                    .custom
                                    .iter()
                                    .find(|(_, _, stack)| stack.entity_id() == id)
                            {
                                stack.update(cx, |s, c| s.set_orderbook_suspended(true, c));
                            }
                        })
                        .ok();
                    });
                })
                .detach();
            }
        }
    }
}

/// Whether a tab already holds exactly the wanted charts, in any order.
fn same_charts(open: &[(CoreId, String)], wanted: &[(CoreId, String)]) -> bool {
    open.len() == wanted.len() && wanted.iter().all(|chart| open.contains(chart))
}

/// Resolve a single click or Enter before the bulk command consumes the new tab's membership.
pub(super) fn open_picked_coin(
    slot: super::popup_slot::PopupSlot,
    selected: &mut Vec<(CoreId, String)>,
    coin: (CoreId, String),
) -> Option<(CoreId, String)> {
    if slot.picking_for_new_tab() {
        selected.clear();
        selected.push(coin);
        None
    } else {
        Some(coin)
    }
}

/// Coin search in the tab strip. The selected coin opens on the ACTIVE tab (Main → fullscreen
/// chart; Add/Custom → its stack). Popup plumbing lives in [`super::common`].
impl CoinPopupHost for ChartTabs {
    fn coin_search(&self) -> &super::common::CoinSearch {
        &self.coin_search
    }

    fn coin_search_mut(&mut self) -> &mut super::common::CoinSearch {
        &mut self.coin_search
    }

    fn coin_bucket(&self, b: &Backend) -> Option<ChartBucket> {
        super::coin_search_bucket(
            &self.active,
            super::auto_workspace_chart_core(b, &self.group),
        )
    }

    /// A single pick on the plus shortcut routes through normal scope checks and persistence.
    fn open_picked_coin(&mut self, core: CoreId, market: String, cx: &mut Context<Self>) {
        if let Some((core, market)) =
            open_picked_coin(self.popup_slot(), &mut self.coin_selected, (core, market))
        {
            // Closing the last declared tab leaves Main as a placeholder. Only an
            // actual pick should add it to the preset and reveal its chart.
            if self.active == Tab::Main && !self.includes_tab(&Tab::Main) {
                self.ensure_main(cx);
                self.sync_inactive_chart_visibility(cx);
            }
            self.open_coin_on_active(core, market, cx);
        } else {
            self.open_selected_in_new_tab(cx);
        }
    }
}

#[cfg(test)]
mod tests;
