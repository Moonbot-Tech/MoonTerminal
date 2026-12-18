//! News panel: the window group's news feed, merged across the scoped cores and deduplicated by
//! `meta.id`.
//!
//! moonproto delivers news per core; the same item arrives from every subscribed core with the same
//! `meta.id`, so this panel merges the scoped cores' logical items by id (preferring a translated
//! copy) and shows one row each, newest first. `CoreData::news_rev` gates the rebuild so the panel
//! repaints only when the reduced set changes.
//!
//! Toolbar: a Coin filter (a cores-style checkbox `MoonDropdown`), a Tags filter (a custom popover
//! with a visibility checkbox AND a colour picker per tag — the picker cannot live in a plain
//! `MoonDropdown`), a Translate toggle (Russian translation vs the delivered original — display only,
//! since moonproto has no terminal→core translate command), and a text search. The Tags popover is
//! filled from the service tag CATALOG (every known topic), not just the tags present on the loaded
//! items, because entity tags are sparse. Tag colours are assigned LOCALLY and persisted in
//! `news_tags.json` (`NewsTagSettings`); the wire colour is ignored because different news cores carry
//! different colour settings. This module owns data, filters, and lifecycle; [`render`] owns cards.

mod clip;
mod render;
mod unread;

#[cfg(test)]
mod tests;

// The chart's news-mark hover card reuses this panel's badge so a source reads the same on both.
pub(crate) use render::badge as news_badge;

use std::collections::HashSet;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    DockArea, MoonButton, MoonButtonSize, MoonButtonVariant, MoonCheckbox,
    MoonContextMenuWindowExt as _, MoonDropdown, MoonInput, MoonInputEvent, MoonInputState,
    MoonMenuItem, MoonNotification, MoonPalette, MoonPopover, MoonPopoverPlacement,
    MoonTooltipView, MoonWindowExt as _, Panel, PanelEvent, PanelState, h_flex, v_flex,
};
use rust_i18n::t;

use crate::Backend;
use crate::controls::coin_search;
use crate::design;
use moon_core::config::NewsTagSettings;
use moon_core::feed::NewsItem;
use moon_core::session::core_order::{CoreOrder, OrderedCores};
// The tag filter is shared with the chart's news marks so hiding a topic clears it from both.
use moon_core::feed::news_marks::tag_visible;
use moon_core::session::CoreId;

/// Ceiling on logical items shown after the cross-core merge. The per-core ring is 50, so this is a
/// generous cap across a multi-core group.
const MAX_NEWS_DISPLAY: usize = 200;

/// Most items that may flash from ONE feed update.
///
/// A bigger jump is the core's news ring arriving at once (first connect, or ids rotating back in),
/// not news happening: the terminal learns 50 items in one go and lighting the whole feed would say
/// nothing. Cost of the guard: a genuine burst of more than this many items lands without a tint.
const FLASH_BATCH_MAX: usize = 3;

/// Stable panel identity: the dock persistence key, and the key this panel's tab-badge state
/// (counter switches, read watermark) is stored under.
const PANEL_NAME: &str = "News";

/// Theme-adaptive choices retained alongside the fixed RGB picker. Their symbolic keys persist
/// unchanged in `news_tags.json`; custom colors instead store `#RRGGBB`.
pub(super) const TAG_PALETTE: [&str; 4] = ["red", "amber", "green", "blue"];

/// Resolve a symbolic theme key or fixed `#RRGGBB`; unknown and neutral keys paint nothing.
fn key_color(key: &str, p: MoonPalette) -> Option<u32> {
    match key {
        "red" => Some(p.red),
        "amber" => Some(p.amber),
        "green" => Some(p.green),
        "blue" => Some(p.blue),
        _ => NewsTagSettings::custom_rgb(key),
    }
}

/// The colour a single tag paints with, or `None` when the user left it neutral.
///
/// THE one place a tag becomes a colour: the panel's rail and chips and the chart's news marks all
/// call it, so a gem's wedges cannot disagree with the card that explains them.
pub(crate) fn tag_color(tag: &str, settings: &NewsTagSettings, p: MoonPalette) -> Option<u32> {
    settings
        .color(&tag.to_lowercase())
        .and_then(|k| key_color(k, p))
}

/// Fold the tag palette's colours into a signature, so a theme switch rebuilds anything that
/// resolved a tag colour earlier (the chart's marks bake them into GPU instances).
pub(crate) fn tag_palette_sig(p: MoonPalette) -> u64 {
    TAG_PALETTE
        .iter()
        .filter_map(|k| key_color(k, p))
        .fold(0u64, |acc, c| acc.wrapping_mul(31).wrapping_add(c as u64))
}

/// Format Unix milliseconds as a selected-zone `DD.MM.YYYY` subscription date.
///
/// Args:
///     ms: Absolute UTC Unix timestamp in milliseconds.
///     zone: Selected IANA display zone.
///
/// Returns:
///     Civil date label, or an empty string outside jiff's range.
fn fmt_date(ms: i64, zone: &jiff::tz::TimeZone) -> String {
    moon_core::util::display_time::at_millis(ms, zone)
        .map(|dt| dt.strftime("%d.%m.%Y").to_string())
        .unwrap_or_default()
}

/// Whether any of the item's text (all languages), tickers, or tags contain the lowercased query.
fn item_matches_query(item: &NewsItem, q: &str) -> bool {
    item.en.to_lowercase().contains(q)
        || item.ru.to_lowercase().contains(q)
        || item.es.to_lowercase().contains(q)
        || item.coins.iter().any(|c| c.to_lowercase().contains(q))
        || item.tags.iter().any(|t| t.to_lowercase().contains(q))
}

/// Group-scoped News panel for a dock tab or detached window.
pub struct NewsView {
    backend: Entity<Backend>,
    /// IANA zone selected by the shared header clock for subscription dates.
    display_zone: jiff::tz::TimeZone,
    group: String,
    /// Show the Russian translation (English fallback) when on; the delivered original when off.
    translate: bool,
    /// Selected coins to show; empty shows every coin.
    coin_filter: HashSet<String>,
    /// Free-text search over body/tickers/tags.
    query: Entity<MoonInputState>,
    /// Card ids whose latency chain is currently expanded.
    expanded: HashSet<String>,
    /// The merged service tag catalog across the scoped cores (labels without a leading `#`) — the
    /// full topic vocabulary the Tags popover lists, rebuilt with the news set.
    catalog: Vec<String>,
    /// Whether the Tags popover is open (the Coin filter is a `MoonDropdown` that tracks its own).
    tags_open: bool,
    cache_sig: Option<u64>,
    cached: Rc<Vec<NewsItem>>,
    /// When each recently arrived item showed up, keyed by `meta.id` — what drives the arrival tint.
    ///
    /// Filled by comparing consecutive feeds rather than from `recv_terminal_ms`: that stamp is set
    /// for the WHOLE ring when a core first connects, so it would light every card at startup.
    /// The shared [`crate::pulse::Arrivals`] owns the pruning and the timer flag, so this panel and
    /// the Profit Monitor cannot disagree about how long a highlight lasts.
    flash: crate::pulse::Arrivals<String>,
    /// What the counters were last computed from: `(watermark, counters_on, merged)`. Cached so the
    /// per-frame badge path tests fields instead of hashing panel names in the settings maps, and
    /// so the observe hook can tell a badge-only change from a feed change.
    badge: (i64, bool, bool),
    /// Unread counts per tag-colour bucket, recomputed with the news set and the read watermark.
    unread: unread::Counts,
    /// Unread items counted once each (not per colour) — what the merged badge shows.
    unread_total: usize,
    /// Newest usable news time in the merged feed, already past the future-skew guard. Cached so
    /// marking the feed read is O(1) and stable between rebuilds — a value recomputed from the
    /// clock would creep forward and rewrite the settings file on every frame.
    newest_ms: i64,
    dock: Option<WeakEntity<DockArea>>,
    focus: FocusHandle,
}

impl NewsView {
    /// Build a group News collector whose merge and actions follow the effective workspace scope.
    ///
    /// Args:
    ///     backend: Shared terminal data, settings, and workspace authority.
    ///     group: Window group whose news feeds supply this panel.
    ///     window: Owning window used to initialize input state.
    ///     cx: Panel context used to register feed, workspace, clock, and settings observers.
    ///
    /// Returns:
    ///     Initialized News panel with its initial scoped cache and unread watermark reconciled.
    pub fn new(
        backend: Entity<Backend>,
        group: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let display_zone =
            moon_core::util::display_time::zone_or_utc(backend.read(cx).header_clock_zone());
        // Rebuild + repaint only when the scoped cores' news revision changes. News is event-driven
        // and low-volume, so no periodic idle refresh is needed.
        //
        // A moved watermark or a flipped switch is handled separately from a changed feed: it needs
        // the counters recomputed, not the cross-core merge redone.
        cx.observe(&backend, |this, backend, cx| {
            let b = backend.read(cx);
            let sig = this.news_sig(b);
            if this.cache_sig != Some(sig) {
                this.rebuild(b);
                // First feed this profile ever receives: the core backfills its whole ring on
                // connect, and announcing history nobody was ever offered is noise, not news. Anchor
                // on it once — the panel need not have been looked at, and after this the watermark
                // is non-zero forever. Runs here rather than in the constructor because at
                // construction the session store is still empty (`newest_ms == 0`), which is the
                // state that made an earlier attempt at this a silent no-op.
                if this.badge.0 == 0 && this.newest_ms > 0 {
                    this.mark_read(cx);
                }
                // Fade the arrival tint from a 10 Hz timer rather than a GPUI animation: an
                // animation repaints the whole window at vblank for its full 2 s. See
                // `crate::pulse`.
                crate::pulse::arm(this, cx, |s| s.flash.armed(), |s| s.flash.live());
                cx.notify();
            } else if this.badge != this.badge_state(b) {
                this.recount(b);
                cx.notify();
            }
        })
        .detach();

        let workspace_revision = backend.read(cx).workspace_revision();
        cx.observe(&workspace_revision, |this, _revision, cx| {
            let backend = this.backend.clone();
            let b = backend.read(cx);
            // WorkspaceRevision is authoritative even when two scopes collide in the folded news
            // signature. Replacing scope-owned caches is silent: history revealed by navigation
            // is not a fresh arrival and must not flash.
            this.rebuild_workspace_scope(b);
            cx.notify();
        })
        .detach();

        let display_time_revision = backend.read(cx).display_time_revision.clone();
        cx.observe(&display_time_revision, |this, _revision, cx| {
            let zone = moon_core::util::display_time::zone_or_utc(
                this.backend.read(cx).header_clock_zone(),
            );
            if zone != this.display_zone {
                this.display_zone = zone;
                cx.notify();
            }
        })
        .detach();

        // Search input: a change only re-filters at render time, so just repaint.
        let query = cx.new(|cx| MoonInputState::new(window, cx));
        cx.subscribe(&query, |_this, _e, ev: &MoonInputEvent, cx| {
            if matches!(ev, MoonInputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        let mut this = Self {
            backend,
            display_zone,
            group,
            translate: true,
            coin_filter: HashSet::new(),
            query,
            expanded: HashSet::new(),
            catalog: Vec::new(),
            tags_open: false,
            cache_sig: None,
            cached: Rc::new(Vec::new()),
            flash: crate::pulse::Arrivals::default(),
            badge: (0, true, false),
            unread: unread::Counts::default(),
            unread_total: 0,
            newest_ms: 0,
            dock: None,
            focus: cx.focus_handle(),
        };
        let b = this.backend.clone();
        this.rebuild(b.read(cx));
        // Opening the panel for the first time on a profile that never had one: whatever the store
        // already holds is history nobody was offered, so anchor on it HERE, before the next item
        // arrives. Doing it only from the observe hook would delay the anchor to the next feed
        // change and swallow that change with it. The hook keeps the cold-start case, where the
        // store is still empty at construction and there is nothing to anchor on yet.
        if this.badge.0 == 0 && this.newest_ms > 0 {
            this.mark_read(cx);
        }
        this
    }

    /// Return the effective workspace cores in canonical group order.
    fn scope_cores(&self, b: &Backend) -> OrderedCores {
        let scope =
            b.effective_workspace_scope(&self.group, crate::workspace::RetainedCoreScope::All);
        CoreOrder::new(&b.config).from_sessions(b.session.sessions(), |session| {
            session.group == self.group && scope.contains(session.id)
        })
    }

    /// Fold the scoped cores' id + news revision, plus the local tag-colour revision and the tab-
    /// badge revision, into a change signature. `news_rev` bumps on a snapshot change (items OR
    /// catalog); the colour rev makes a colour edit in one open News view repaint the others; the
    /// badge rev carries the read watermark, so marking the feed read recounts the badge through
    /// the same single path a new item takes.
    fn news_sig(&self, b: &Backend) -> u64 {
        let store = b.session.store();
        let base = self.scope_cores(b).iter().fold(0u64, |a, (id, _)| {
            let rev = store.core(*id).map(|c| c.news_rev).unwrap_or(0);
            a.wrapping_mul(31)
                .wrapping_add(*id)
                .wrapping_mul(31)
                .wrapping_add(rev)
        });
        base.wrapping_mul(31)
            .wrapping_add(b.news_tag_settings.rev())
    }

    /// The badge state this panel renders from: the read watermark plus the two display switches.
    ///
    /// Deliberately NOT folded into [`Self::news_sig`]: the settings revision behind it is global,
    /// so a read-mark in one window group would re-run every other group's cross-core merge. This
    /// is compared field by field instead, and a change costs a recount of the list already built.
    fn badge_state(&self, b: &Backend) -> (i64, bool, bool) {
        (
            b.tab_badges.watermark(PANEL_NAME, &self.group),
            b.tab_badges.counters_visible(PANEL_NAME),
            b.tab_badges.counters_merged(PANEL_NAME),
        )
    }

    /// Merge the scoped cores' logical news by `meta.id` (preferring a translated copy), newest first.
    ///
    /// Peak allocation is bounded by `scoped_cores × 50` (the per-core ring cap) before the
    /// `MAX_NEWS_DISPLAY` truncation. In practice the same news carries the same `meta.id` across
    /// cores, so the map dedups back to ~one ring; the transient upper bound only matters under a
    /// many-core group whose cores report entirely distinct news, and even then it is freed after
    /// each (infrequent) news-change rebuild.
    fn collect(&self, b: &Backend) -> Vec<NewsItem> {
        use std::collections::HashMap;
        let store = b.session.store();
        let mut order: Vec<String> = Vec::new();
        let mut map: HashMap<String, NewsItem> = HashMap::new();
        for (id, _name) in self.scope_cores(b) {
            let Some(core) = store.core(id) else {
                continue;
            };
            for item in &core.news.items {
                match map.get_mut(&item.id) {
                    None => {
                        order.push(item.id.clone());
                        map.insert(item.id.clone(), item.clone());
                    }
                    // Across cores the same news can be original on one and translated on another;
                    // keep the translated copy (the rule lives on `NewsItem`, shared with the chart).
                    Some(existing) => {
                        existing.merge_core_copy(item);
                    }
                }
            }
        }
        let mut items: Vec<NewsItem> = order.into_iter().filter_map(|id| map.remove(&id)).collect();
        // Newest first; stable sort keeps first-seen order among equal times.
        items.sort_by_key(|it| std::cmp::Reverse(it.time_ms));
        items.truncate(MAX_NEWS_DISPLAY);
        items
    }

    /// Union the scoped cores' tag catalogs (labels without `#`), deduped case-insensitively in
    /// first-seen (catalog) order. The vocabulary is identical across cores, so it dedups to one list.
    fn collect_catalog(&self, b: &Backend) -> Vec<String> {
        let store = b.session.store();
        let mut out: Vec<String> = Vec::new();
        for (id, _name) in self.scope_cores(b) {
            let Some(core) = store.core(id) else {
                continue;
            };
            for name in &core.news.catalog {
                if !out.iter().any(|x| x.eq_ignore_ascii_case(name)) {
                    out.push(name.clone());
                }
            }
        }
        out
    }

    fn rebuild(&mut self, b: &Backend) {
        // The FIRST build is the feed the panel opened with — it is history, not arrivals, so it
        // seeds the known set silently.
        let first_build = self.cache_sig.is_none();
        self.cache_sig = Some(self.news_sig(b));
        let next = self.collect(b);
        if !first_build {
            let known: HashSet<&str> = self.cached.iter().map(|i| i.id.as_str()).collect();
            let fresh: Vec<String> = next
                .iter()
                .filter(|i| !known.contains(i.id.as_str()))
                .map(|i| i.id.clone())
                .collect();
            if !fresh.is_empty() && fresh.len() <= FLASH_BATCH_MAX {
                self.flash.mark(fresh);
            }
        }
        self.cached = Rc::new(next);
        // Keep only tints that can still be drawn: an item still in the feed, still inside FLASH.
        let live: HashSet<&str> = self.cached.iter().map(|i| i.id.as_str()).collect();
        self.flash.retain_live(|id| live.contains(id.as_str()));
        self.catalog = self.collect_catalog(b);
        self.recount(b);
    }

    /// Replace every scope-owned cache after an authoritative workspace revision.
    ///
    /// Args:
    ///     b: Backend snapshot carrying the new effective scope and news stores.
    ///
    /// Returns:
    ///     Nothing; feed, catalog, flash state, signature, and counters are replaced in place.
    fn rebuild_workspace_scope(&mut self, b: &Backend) {
        self.cache_sig = Some(self.news_sig(b));
        self.cached = Rc::new(self.collect(b));
        self.catalog = self.collect_catalog(b);
        self.flash.clear();
        self.recount(b);
    }

    /// Recompute the badge counters against the stored watermark, without touching the feed.
    ///
    /// Split from [`Self::rebuild`] because marking read or flipping a switch changes only the
    /// counters: the merged item list, its sort and the tag catalog are all unaffected, and redoing
    /// them would put a cross-core merge on the path of every read-mark in every window group.
    fn recount(&mut self, b: &Backend) {
        let now = moon_chart::paint::now_unix_ms() as i64;
        self.badge = self.badge_state(b);
        let scan = unread::scan(&self.cached, self.badge.0, now, &b.news_tag_settings);
        self.unread = scan.counts;
        self.unread_total = scan.total;
        self.newest_ms = scan.newest_ms;
    }

    /// Mark everything currently in the feed as read, if that moves the watermark forward.
    ///
    /// The mark is [`Self::newest_ms`], which changes only on a rebuild, so a run of frames with no
    /// new news marks nothing. The write is DEFERRED: `tab_badges_dirty` is drained by the same
    /// debounce loop that persists the layout, because this runs from the render path and a
    /// synchronous fsync there would stall the frame.
    ///
    /// This view recounts ITSELF rather than waiting for its own `observe` to fire. Called from the
    /// render path, the backend notify it emits lands mid-draw, where the window suppresses
    /// notifications for entities it is already drawing — so the observe hook may never run and the
    /// tab would keep showing counts the user has just read. Other views in other groups still get
    /// there through the notify; this one does not depend on it.
    fn mark_read(&mut self, cx: &mut Context<Self>) {
        let mark = self.newest_ms;
        if mark <= 0 || self.badge.0 >= mark {
            return;
        }
        self.backend.update(cx, |b, bcx| {
            if b.tab_badges.mark_read(PANEL_NAME, &self.group, mark) {
                b.tab_badges_dirty = true;
                bcx.notify();
            }
        });
        let b = self.backend.clone();
        self.recount(b.read(cx));
        cx.notify();
    }

    fn set_translate(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.translate != on {
            self.translate = on;
            cx.notify();
        }
    }

    /// Copy one card to the clipboard as Telegram-ready text, and say so.
    ///
    /// Looked up by id rather than handed the item, so the render path captures nothing but the id
    /// and the text is built only when the button is actually pressed. An item that yields no text
    /// at all writes NOTHING: silently wiping what the user had in their clipboard is worse than a
    /// button that appears to do nothing.
    ///
    /// Args:
    ///     id: Stable id of the cached news card being copied.
    ///     window: Window that receives the success notification.
    ///     cx: View context used for clipboard access and notification publication.
    ///
    /// Returns:
    ///     Nothing; the clipboard is left untouched when the item is missing or empty.
    fn copy_card(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.cached.iter().find(|it| it.id == id) else {
            return;
        };
        let text = clip::telegram_text(item, self.translate, &self.display_zone);
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        window.push_notification(MoonNotification::success(t!("news.copied").to_string()), cx);
    }

    /// Toggle a card's expanded latency chain.
    fn toggle_expand(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id.to_string());
        }
        cx.notify();
    }

    // ---- filters ------------------------------------------------------------------------------

    /// Whether a card passes ALL active filters: coin selection, tag visibility (from the persisted
    /// settings), and the search query (already lowercased).
    fn passes(&self, item: &NewsItem, q: &str, settings: &NewsTagSettings) -> bool {
        self.coin_ok(item)
            && tag_visible(item, settings)
            && (q.is_empty() || item_matches_query(item, q))
    }

    /// Coin filter: empty selection shows all; otherwise the item must carry a selected coin.
    fn coin_ok(&self, item: &NewsItem) -> bool {
        self.coin_filter.is_empty() || item.coins.iter().any(|c| self.coin_filter.contains(c))
    }

    /// Unique coins across the merged items, sorted — the Coin popover's row set.
    fn coin_catalog(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for item in self.cached.iter() {
            for c in &item.coins {
                if !out.iter().any(|x| x == c) {
                    out.push(c.clone());
                }
            }
        }
        out.sort();
        out
    }

    fn toggle_coin(&mut self, coin: &str, on: bool, cx: &mut Context<Self>) {
        let changed = if on {
            self.coin_filter.insert(coin.to_string())
        } else {
            self.coin_filter.remove(coin)
        };
        if changed {
            cx.notify();
        }
    }

    /// Clear the coin selection (show every coin).
    fn clear_coins(&mut self, cx: &mut Context<Self>) {
        if !self.coin_filter.is_empty() {
            self.coin_filter.clear();
            cx.notify();
        }
    }

    /// The Tags popover row set: the service catalog (every known topic) plus any tag present on a
    /// loaded item but missing from the catalog. Returns `(key, label)` deduped by case-folded key,
    /// catalog first; `label` is shown as `#label`.
    fn tag_rows(&self) -> Vec<(String, String)> {
        let mut rows: Vec<(String, String)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for name in &self.catalog {
            let key = name.to_lowercase();
            if seen.insert(key.clone()) {
                rows.push((key, name.clone()));
            }
        }
        for item in self.cached.iter() {
            for tag in &item.tags {
                let key = tag.to_lowercase();
                if seen.insert(key.clone()) {
                    rows.push((key, tag.clone()));
                }
            }
        }
        rows
    }

    /// Hide or show a single tag in the persisted settings, saving + notifying on a real change.
    fn toggle_tag_hidden(&mut self, key: &str, hidden: bool, cx: &mut Context<Self>) {
        self.backend.update(cx, |b, bcx| {
            if b.news_tag_settings.set_hidden(key, hidden) {
                b.news_tag_settings.save();
                bcx.notify();
            }
        });
    }

    /// Master toggle: show all (clear every hidden tag AND show tagless) or hide all (hide every
    /// listed tag AND tagless). Persisted.
    fn set_all_tags_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        let keys: Vec<String> = self.tag_rows().into_iter().map(|(k, _)| k).collect();
        self.backend.update(cx, |b, bcx| {
            let a = b.news_tag_settings.set_all_hidden(keys, hidden);
            let c = b.news_tag_settings.set_hide_untagged(hidden);
            if a || c {
                b.news_tag_settings.save();
                bcx.notify();
            }
        });
    }

    /// Hide or show tagless news in the persisted settings.
    fn set_hide_untagged(&mut self, hide: bool, cx: &mut Context<Self>) {
        self.backend.update(cx, |b, bcx| {
            if b.news_tag_settings.set_hide_untagged(hide) {
                b.news_tag_settings.save();
                bcx.notify();
            }
        });
    }

    // ---- dropdowns (cores-style checkbox multi-select) ----------------------------------------

    /// The Coin filter: a `MoonDropdown` with an "all coins" item plus a checkbox per coin present,
    /// mirroring the cores selector (`close_on_select(false)` keeps it open across ticks).
    fn coins_dropdown(&self, cx: &mut Context<Self>) -> MoonDropdown {
        let coins = self.coin_catalog();
        let all_label = t!("news.coin.all").to_string();
        let all_on = self.coin_filter.is_empty();
        let cur = match self.coin_filter.len() {
            0 => all_label.clone(),
            1 => self.coin_filter.iter().next().cloned().unwrap_or_default(),
            n => t!("news.coin.n", n = n).to_string(),
        };
        let entity = cx.entity();
        let ent_all = entity.clone();
        let mut menu = MoonDropdown::new("news-coins")
            .label(cur)
            .trigger_caret(true)
            .trigger_variant(MoonButtonVariant::Soft)
            .trigger_size(MoonButtonSize::density(cx))
            .fit_trigger_width(118.0, 260.0)
            .fit_menu_width(140.0, 560.0)
            .menu_max_height_ui(360.0)
            .close_on_select(false)
            .item(
                MoonMenuItem::with_key("news-coins-all", all_label)
                    .checked(all_on)
                    .selected(all_on)
                    .on_click(move |_, _, app| ent_all.update(app, |t, c| t.clear_coins(c))),
            );
        for coin in coins {
            let on = self.coin_filter.contains(&coin);
            let ent = entity.clone();
            // Key by the coin value (not an enumerate index) so GPUI element identity is stable when
            // the sorted list reorders across renders.
            menu = menu.item(
                MoonMenuItem::with_key(format!("news-coin-{coin}"), coin.clone())
                    .checked(on)
                    .selected(on)
                    .on_click(move |_, _, app| {
                        ent.update(app, |t, c| {
                            let on = !t.coin_filter.contains(&coin);
                            t.toggle_coin(&coin, on, c);
                        })
                    }),
            );
        }
        menu
    }

    /// The Tags filter: a custom popover (a `MoonDropdown`'s menu items hold only a checkbox + label,
    /// so the colour picker cannot live there). The trigger is the SAME `MoonButton` the coin dropdown
    /// emits, so the pills match; the body has a show-all/hide-all header, a "no tags" toggle, and one
    /// row per tag (catalog + loaded items) with a visibility checkbox and a LOCAL colour picker.
    fn tags_popover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let settings = self.backend.read(cx).news_tag_settings.clone();
        let active = settings.any_filter();
        let label = self.tags_label(&settings);
        let trigger = self.tags_trigger(label, active, cx);
        // Built ONLY while open: `MoonPopover` takes its content eagerly, so a shut popover would
        // otherwise rebuild a row-with-colour-picker for every tag in the catalog on every render of
        // the panel, and throw the tree away. (The settings clone above stays — the trigger label
        // needs it whether the popover is open or not.)
        let content = self.tags_open.then(|| self.tags_content(cx));
        let mut popover = MoonPopover::new("news-tags-popover")
            .placement(MoonPopoverPlacement::BottomStart)
            .content_width_ui(260.0)
            .close_on_content_click(false)
            // Close on an outside click, like the Main core-settings popover. Swatch/checkbox clicks
            // are INSIDE the content, and `close_on_content_click(false)` keeps them from dismissing
            // it, so the picker still works.
            .overlay_closable(true)
            .open(self.tags_open)
            .on_open_change(move |open, _w, app| {
                entity.update(app, |t, cx| {
                    t.tags_open = open;
                    cx.notify();
                });
            })
            .trigger(trigger);
        if let Some(content) = content {
            popover = popover.content(content);
        }
        popover
    }

    /// Return the localized Tags trigger label and its visible-count summary.
    fn tags_label(&self, settings: &NewsTagSettings) -> String {
        let rows = self.tag_rows();
        let total = rows.len() + 1; // +1 for the "no tags" bucket
        let shown = rows.iter().filter(|(k, _)| !settings.is_hidden(k)).count()
            + usize::from(!settings.hide_untagged());
        if shown >= total {
            format!("{} · {}", t!("news.tags"), t!("news.tags.all_count"))
        } else {
            format!("{} {shown}/{total}", t!("news.tags"))
        }
    }

    /// Build the Tags popover trigger with the same fitted geometry as the coin dropdown.
    ///
    /// The popover wrapper owns open/close behavior; `selected` brightens the trigger while a
    /// filter is active.
    fn tags_trigger(&self, label: String, active: bool, cx: &App) -> impl IntoElement + use<> {
        let (label, trigger_w) = MoonDropdown::fitted_trigger_label(
            cx,
            &label,
            MoonButtonSize::density(cx),
            118.0,
            260.0,
        );
        MoonButton::new("news-tags-trigger")
            .label(label)
            .variant(MoonButtonVariant::Soft)
            .mono(true)
            .selected(active)
            .width(trigger_w)
            .render()
    }

    /// Popover body: show-all/hide-all header, a "no tags" visibility toggle, then one row per tag.
    fn tags_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = MoonPalette::active(cx);
        let rows = self.tag_rows();
        let empty = rows.is_empty();
        let settings = self.backend.read(cx).news_tag_settings.clone();
        let head = h_flex()
            .w_full()
            .items_center()
            .gap(design::ui_px(cx, 6.0))
            .child(
                MoonButton::new("news-tags-showall")
                    .label(t!("news.tags.show_all").to_string())
                    .variant(MoonButtonVariant::Ghost)
                    .on_click(cx.listener(|this, _, _w, cx| this.set_all_tags_hidden(false, cx)))
                    .render(),
            )
            .child(
                MoonButton::new("news-tags-hideall")
                    .label(t!("news.tags.hide_all").to_string())
                    .variant(MoonButtonVariant::Ghost)
                    .on_click(cx.listener(|this, _, _w, cx| this.set_all_tags_hidden(true, cx)))
                    .render(),
            )
            .child(div().flex_1())
            .child(crate::panels::popup_close_button(
                "news-tags-close",
                cx.listener(|this, _, _w, cx| {
                    this.tags_open = false;
                    cx.notify();
                }),
            ));
        // "No tags" visibility toggle — untagged news carry nothing to colour, so it has no swatches.
        let untagged = self.untagged_row(!settings.hide_untagged(), cx);
        let tag_rows: Vec<AnyElement> = rows
            .into_iter()
            .map(|(key, label)| {
                let hidden = settings.is_hidden(&key);
                let current = settings.color(&key).map(str::to_string);
                self.tag_row(key, label, hidden, current, p, cx)
            })
            .collect();
        // Chrome is MoonPopover's; see `popover_contents_do_not_paint_a_second_surface`.
        v_flex()
            .id("news-tags-content")
            .w_full()
            .gap(design::ui_px(cx, 4.0))
            .font_family(design::ui_font())
            .child(head)
            .child(untagged)
            .when(empty, |this| {
                this.child(
                    div()
                        .text_size(design::t_caption(cx))
                        .text_color(rgb(p.text_muted))
                        .child(t!("news.tags.empty").to_string()),
                )
            })
            .child(
                v_flex()
                    .id("news-tags-list")
                    .w_full()
                    .gap(design::ui_px(cx, 2.0))
                    .max_h(design::ui_px(cx, 300.0))
                    .overflow_y_scroll()
                    .children(tag_rows),
            )
            .into_any_element()
    }

    /// The "no tags" row: a visibility checkbox for news that carry no tags at all (no colour picker).
    /// `shown` is the checkbox state (checked = show tagless news).
    fn untagged_row(&self, shown: bool, cx: &mut Context<Self>) -> AnyElement {
        let checkbox = MoonCheckbox::new("news-untagged-vis")
            .label(t!("news.tags.untagged").to_string())
            .checked(shown)
            .on_change(cx.listener(|this, checked: &bool, _w, cx| {
                this.set_hide_untagged(!*checked, cx);
            }));
        div()
            .w_full()
            .py(design::ui_px(cx, 2.0))
            .child(checkbox)
            .into_any_element()
    }

    /// One tag row: visibility, symbolic/neutral colors, and a fixed RGB picker. `key` is the
    /// case-folded identity used for hide state and the colour map; `label` is the display form;
    /// `hidden`/`current` are read from the persisted settings by the caller.
    fn tag_row(
        &self,
        key: String,
        label: String,
        hidden: bool,
        current: Option<String>,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cb_key = key.clone();
        // User-defined tag identifiers are values rather than prose, so the label is mono.
        let checkbox = MoonCheckbox::new(SharedString::from(format!("news-tagvis-{key}")))
            .label(format!("#{label}"))
            .mono(true)
            .checked(!hidden)
            .on_change(cx.listener(move |this, checked: &bool, _w, cx| {
                this.toggle_tag_hidden(&cb_key, !*checked, cx);
            }));

        let mut swatches = h_flex().items_center().gap(design::ui_px(cx, 4.0));
        for pkey in TAG_PALETTE {
            let c = key_color(pkey, p).unwrap_or(p.text_muted);
            let selected = current.as_deref() == Some(pkey);
            let sw_key = key.clone();
            swatches = swatches.child(
                div()
                    .id(SharedString::from(format!("nt-{key}-{pkey}")))
                    .w(design::ui_px(cx, 14.0))
                    .h(design::ui_px(cx, 14.0))
                    .rounded(design::ui_px(cx, 3.0))
                    .bg(rgb(c))
                    .cursor_pointer()
                    .border_color(rgb(if selected { p.text } else { p.border }))
                    .map(|d| if selected { d.border_2() } else { d.border_1() })
                    .on_click(cx.listener(move |this, _, _w, cx| {
                        this.set_tag_color(&sw_key, Some(pkey), cx);
                    })),
            );
        }
        let none_selected = current.is_none();
        let none_key = key.clone();
        swatches = swatches.child(
            div()
                .id(SharedString::from(format!("nt-{key}-none")))
                .w(design::ui_px(cx, 14.0))
                .h(design::ui_px(cx, 14.0))
                .rounded(design::ui_px(cx, 3.0))
                .bg(rgb(p.surface))
                .cursor_pointer()
                .border_color(rgb(if none_selected { p.text } else { p.border }))
                .map(|d| {
                    if none_selected {
                        d.border_2()
                    } else {
                        d.border_1()
                    }
                })
                .flex()
                .items_center()
                .justify_center()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.text_muted))
                .child("×")
                .on_click(cx.listener(move |this, _, _w, cx| {
                    this.set_tag_color(&none_key, None, cx);
                })),
        );

        // Entering fixed mode writes the resolved RGB even when it equals a theme swatch.
        // Otherwise a same-value HEX commit would emit no Change and stay theme-adaptive.
        let fixed = current.as_deref().and_then(NewsTagSettings::custom_rgb);
        let seed = current
            .as_deref()
            .and_then(|value| key_color(value, p))
            .unwrap_or(p.text_muted);
        let fixed_key = key.clone();
        let fixed_toggle = MoonCheckbox::new(SharedString::from(format!("nt-fixed-{key}")))
            .label(t!("chart_labels.color_fixed").to_string())
            .checked(fixed.is_some())
            .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                let color = checked.then(|| format!("#{seed:06X}"));
                this.set_tag_color(&fixed_key, color.as_deref(), cx);
            }));
        let picker = fixed.map(|value| {
            let weak = cx.entity().downgrade();
            let color_key = key.clone();
            crate::controls::color_picker::ColorPicker::new(
                format!("nt-rgb-{key}"),
                design::hsla_to_rgb8(rgb(value).into()),
                move |color, app| {
                    let color = format!("#{:06X}", design::rgb_to_u32(color));
                    let _ = weak.update(app, |this, cx| {
                        this.set_tag_color(&color_key, Some(&color), cx);
                    });
                },
            )
        });
        v_flex()
            .w_full()
            .gap(design::ui_px(cx, 4.0))
            .py(design::ui_px(cx, 2.0))
            .child(checkbox)
            .child(
                h_flex()
                    .items_center()
                    .flex_wrap()
                    .gap(design::ui_px(cx, 8.0))
                    .child(swatches)
                    .child(fixed_toggle),
            )
            .children(picker)
            .into_any_element()
    }

    /// Assign (`Some`) or clear (`None`) a tag's local colour, saving on a real change. Notifies the
    /// Backend so every open News view repaints (each observe sees the colour rev change).
    fn set_tag_color(&mut self, key: &str, color: Option<&str>, cx: &mut Context<Self>) {
        self.backend.update(cx, |b, bcx| {
            if b.news_tag_settings.set_color(key, color) {
                b.news_tag_settings.save();
                bcx.notify();
            }
        });
    }

    // ---- coin navigation ----------------------------------------------------------------------

    /// Open `coin` on the Main chart, like a normal coin click. If exactly one scoped core trades it,
    /// open immediately; if several do, show a cores picker (core name · exchange) and open the
    /// chosen one; if none, no-op. Reuses `coin_search::search` for enumeration and
    /// `Backend::open_on_main` for the open, so the dedup/activation path matches every other panel.
    ///
    /// Args:
    ///     coin: Display coin selected from one news item.
    ///     pos: Window position used to anchor a multi-core picker.
    ///     window: Owning window used to host the picker.
    ///     cx: View context used to read and update terminal state.
    ///
    /// Returns:
    ///     Nothing; the method opens a chart directly, opens a picker, or leaves state unchanged.
    ///     Picker callbacks revalidate live Auto authority and silently refuse stale candidates.
    fn open_coin(
        &mut self,
        coin: &str,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One market per scoped core that trades EXACTLY this coin, in canonical order. `search` may
        // return several markets per core (BTCUSDT/BTCUSDC) and contains-matches, so filter by the
        // base coin and keep the first market per core.
        let (rows, exchanges) = {
            let b = self.backend.read(cx);
            let scope = self.scope_cores(b);
            let scope_ids: Vec<CoreId> = scope.iter().map(|(core, _)| *core).collect();
            let mut candidates: Vec<(CoreId, String, String)> = Vec::new();
            // Match against the label the CORE gives the market, not a reading of its name: on
            // Hyperliquid spot the name is an index and carries no coin at all. Compared through
            // the shared match key, NOT by raw equality — the catalog token carries a contract
            // tail (`AAVE_RP`, `SOL_0925`), and a news item names the bare coin.
            let wanted = moon_core::symbol::coin_match_key(coin);
            for hit in coin_search::search(b, &self.group, None, coin) {
                if hit.label.match_key() == wanted {
                    candidates.push((hit.core, hit.market, hit.server));
                }
            }
            let rows = scoped_chart_candidates(candidates, &scope_ids);
            // Exchange labels are only needed to disambiguate the multi-core picker.
            let exchanges = if rows.len() > 1 {
                b.session.core_venues().clone()
            } else {
                std::collections::HashMap::new()
            };
            (rows, exchanges)
        };
        match rows.len() {
            0 => {}
            1 => {
                let (core, market, _) = rows.into_iter().next().unwrap();
                let group = self.group.clone();
                self.backend.update(cx, |b, bcx| {
                    if !b.workspace_action_allows_core(Some(&group), core) {
                        return;
                    }
                    // `false`: open without stealing focus, matching every other coin-nav site.
                    b.open_on_main((core, market), false);
                    bcx.notify();
                });
            }
            _ => {
                let backend = self.backend.clone();
                let group = self.group.clone();
                let items: Vec<MoonMenuItem> = rows
                    .into_iter()
                    .map(|(core, market, name)| {
                        // Only a NAMEABLE venue earns a suffix: this row disambiguates two
                        // cores holding the same coin, and " · not identified" disambiguates
                        // nothing while making the row longer.
                        let label = match exchanges.get(&core).filter(|venue| venue.is_nameable()) {
                            Some(venue) => {
                                format!("{name} · {}", crate::controls::venue_label(venue))
                            }
                            None => name,
                        };
                        let backend = backend.clone();
                        let group = group.clone();
                        MoonMenuItem::with_key(format!("news-coin-core-{core}"), label).on_click(
                            move |_, window, app| {
                                window.close_context_menu(app);
                                backend.update(app, |b, bcx| {
                                    if !b.workspace_action_allows_core(Some(&group), core) {
                                        return;
                                    }
                                    b.open_on_main((core, market.clone()), false);
                                    bcx.notify();
                                });
                            },
                        )
                    })
                    .collect();
                window.open_fitted_moon_context_menu(
                    cx,
                    "news-coin-cores",
                    pos,
                    items,
                    240.0,
                    560.0,
                );
            }
        }
    }

    // ---- footer -------------------------------------------------------------------------------

    /// Latest news-subscription validity (Unix ms) across the scoped cores, or `None` if no core
    /// reports one. News arrives from any subscribed core, so the longest-valid wins.
    fn subscription_until(&self, b: &Backend) -> Option<i64> {
        let store = b.session.store();
        self.scope_cores(b)
            .iter()
            .filter_map(|(id, _)| {
                store
                    .core(*id)
                    .and_then(|c| c.license.as_ref())
                    .and_then(|l| l.news_valid_until)
            })
            .max()
    }

    /// Render the footer: a live indicator and the news-subscription status pill.
    fn footer(&self, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let now = moon_chart::paint::now_unix_ms() as i64;
        let (color, text) = match self.subscription_until(self.backend.read(cx)) {
            Some(ms) if ms > now => (
                design::positive_color(p),
                format!(
                    "{} {}",
                    t!("news.sub.until"),
                    fmt_date(ms, &self.display_zone)
                ),
            ),
            Some(_) => (design::danger_color(p), t!("news.sub.expired").to_string()),
            None => (p.text_muted, t!("news.sub.none").to_string()),
        };
        // The subscription is arranged in MoonBot (Menu → Moon News); the pill tooltips that and
        // clicks through to the module page.
        let tip = t!("news.sub.tooltip").to_string();
        let pill = div()
            .id("news-sub-pill")
            .flex_none()
            .px(design::ui_px(cx, 8.0))
            .py(design::ui_px(cx, 1.0))
            .rounded(design::r_button(cx))
            .text_size(design::t_caption(cx))
            .text_color(rgb(color))
            .bg(design::moon_alpha(color, 0.10))
            .border_1()
            .border_color(design::moon_alpha(color, 0.22))
            .cursor_pointer()
            .tooltip(move |_w, cx| {
                cx.new(|_| MoonTooltipView::new(tip.clone()).max_width(320.0))
                    .into()
            })
            .on_click(|_, _w, app: &mut App| {
                app.open_url("https://moonbot.pro/moonbot-pro/modules/moon-news")
            })
            .child(text);
        crate::panels::footer_row(cx)
            .child(design::status_dot(p.green, cx))
            .child(crate::panels::footer_caption(
                t!("news.live").to_string(),
                p,
                cx,
            ))
            .child(div().flex_1())
            .child(pill)
    }
}

/// Filter chart candidates to the effective scope before keeping one market per core.
///
/// Args:
///     candidates: Exact-coin search hits in search order.
///     scope: Effective workspace core ids.
///
/// Returns:
///     First candidate for every in-scope core, preserving search order.
fn scoped_chart_candidates(
    candidates: impl IntoIterator<Item = (CoreId, String, String)>,
    scope: &[CoreId],
) -> Vec<(CoreId, String, String)> {
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter(|(core, _, _)| scope.contains(core))
        .filter(|(core, _, _)| seen.insert(*core))
        .collect()
}

impl EventEmitter<PanelEvent> for NewsView {}
impl Focusable for NewsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Panel for NewsView {
    /// Lite may hide this panel's tab; see [`crate::panels::lite`].
    fn visible(&self, cx: &App) -> bool {
        crate::panels::lite::visible(&self.backend, self.panel_name(), &self.group, cx)
    }
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }
    /// Visible tab caption. `panel_name` is the stable persistence key and stays untouched.
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        crate::persistence::panel_meta::tab_label(self.panel_name())
    }
    /// Unread counters on the dock tab, one pill per tag colour (or a single merged pill).
    ///
    /// The dock asks only the tabs that are NOT in front, so this never has to ask whether it is
    /// being looked at: a feed on screen is already the answer to "what is new". `None` when the
    /// user switched counters off for this panel, or when nothing is unread.
    ///
    /// Reads the cached badge state rather than the settings maps — this is a per-frame path.
    fn title_suffix(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Lite's «Show» flash stands in for the counters for its two seconds.
        if let Some(flash) = crate::panels::lite::tab_flash(self.panel_name(), &self.group, cx) {
            return Some(flash);
        }
        let (_, counters_on, merged) = self.badge;
        if !counters_on {
            return None;
        }
        unread::badges(
            &self.unread,
            merged.then_some(self.unread_total),
            MoonPalette::active(cx),
            cx,
        )
    }
    fn closable(&self, _cx: &App) -> bool {
        true
    }
    fn show_dock_header(&self, _cx: &App) -> bool {
        true
    }
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::persistence::panel_meta::panel_title(self.panel_name())
    }
    fn dump(&self, _cx: &App) -> PanelState {
        crate::persistence::dock_persist::panel_state_with_group(PANEL_NAME, &self.group)
    }
    fn on_added_to(
        &mut self,
        dock_area: WeakEntity<DockArea>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.dock = Some(dock_area);
    }
    fn toolbar_buttons(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        Some(vec![crate::panels::detach_button(
            PANEL_NAME,
            self.group.clone(),
            self.backend.clone(),
            self.dock.clone(),
            cx,
        )])
    }
}

impl Render for NewsView {
    /// Render the News panel: the control bar, the feed and the footer.
    ///
    /// The root fills itself with `table_body` and draws solid rules between the three bands.
    /// Under the Facet skin it paints no fill, so the dock's surface shows through, and the rules
    /// fade toward the panel edges.
    ///
    /// Args:
    ///     window: Host window; the feed counts as read only while it is the active one.
    ///     cx: View context used to read the backend and wire the controls.
    ///
    /// Returns:
    ///     The complete News panel element tree.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _stall = crate::diag::stall::span(crate::diag::stall::StallKind::Render, "news")
            .with_window(|| window.window_handle().window_id().as_u64());
        crate::diag::bump(&crate::diag::NEWS_RENDER);
        let _render_us = crate::diag::scope(&crate::diag::NEWS_RENDER_US);
        // Drawing the feed IS reading it, and this is the one place that means the same thing on
        // every surface: the front dock tab, a detached window, a tile. The window-active guard is
        // what stops the pile from being consumed unseen — an unfocused window still repaints on
        // the shell's clock tick, and "the tab was in front while you worked in another app" is
        // not "you read it".
        if window.is_window_active() {
            self.mark_read(cx);
        }
        let p = MoonPalette::active(cx);
        // Only what a card prints as its age. On the charts' clock, so that a picture of this panel
        // reads the same whenever in a scene run it is taken.
        let now = crate::chartdx::now_unix_ms() as i64;
        let translate = self.translate;
        let settings = self.backend.read(cx).news_tag_settings.clone();
        let expanded = self.expanded.clone();
        // Small by construction (at most FLASH_BATCH_MAX live entries), so this snapshot keeps the
        // card loop free of borrowing self while `cx` is used mutably.
        let flash = self.flash.snapshot();
        let q = self.query.read(cx).value().trim().to_lowercase();
        // Apply the coin / tag / search filters (small N, cheap to materialize).
        let visible: Vec<NewsItem> = self
            .cached
            .iter()
            .filter(|it| self.passes(it, &q, &settings))
            .cloned()
            .collect();

        let controls = h_flex()
            .w_full()
            .flex_none()
            .flex_wrap()
            .gap_2()
            .items_center()
            .px_2()
            .py_1()
            .child(self.coins_dropdown(cx))
            .child(self.tags_popover(cx))
            .child(
                MoonCheckbox::new("news-translate")
                    .label(t!("news.translate").to_string())
                    .checked(self.translate)
                    .on_change(cx.listener(|this, ch: &bool, _w, cx| this.set_translate(*ch, cx))),
            )
            .child(
                div().w(design::font_w_px(cx, 150.0)).flex_none().child(
                    MoonInput::new("news-search")
                        .state(&self.query)
                        .placeholder(t!("news.search").to_string())
                        .size(design::INPUT_SIZE)
                        .cleanable(true),
                ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(design::t_body(cx))
                    .text_color(rgb(p.text_muted))
                    .child(format!("{}", visible.len())),
            );

        let body: AnyElement = if visible.is_empty() {
            // Distinguish "no news at all" from "everything filtered out".
            let msg = if self.cached.is_empty() {
                t!("news.empty")
            } else {
                t!("news.empty_filtered")
            };
            div()
                .flex_1()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(p.text_soft))
                .child(msg.to_string())
                .into_any_element()
        } else {
            v_flex()
                .id("news-feed")
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .children(visible.iter().map(|it| {
                    let exp = expanded.contains(&it.id);
                    let arrived = flash.get(&it.id).copied();
                    render::news_card(
                        it,
                        translate,
                        &settings,
                        now,
                        exp,
                        arrived,
                        &self.display_zone,
                        p,
                        cx,
                    )
                }))
                .into_any_element()
        };

        v_flex()
            .id("news-panel")
            .size_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .track_focus(&self.focus)
            .font_family(design::mono())
            // Facet skin: the body stays unfilled so the dock's own surface shows through, and
            // the rules between the bands fade toward the panel edges.
            .when(!design::is_facet(cx), |this| this.bg(rgb(p.table_body)))
            .child(controls)
            .child(design::panel_rule(
                cx,
                p,
                div().w_full().h(px(1.0)).flex_none().bg(rgb(p.border)),
            ))
            .child(body)
            .child(design::panel_rule(
                cx,
                p,
                div().w_full().h(px(1.0)).flex_none().bg(rgb(p.border)),
            ))
            .child(self.footer(p, cx))
    }
}
