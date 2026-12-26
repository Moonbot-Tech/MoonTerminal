//! Staged core-settings page: the popup's draft, and the send both faces of the gear share.
//!
//! Both tabs edit ONE draft and commit it under a single OK, the way the Moonbot settings window
//! they reproduce does. Nothing reaches the core while the user types: a write sends the core's
//! whole safe-share configuration, so staging is both what the user expects from an OK/Cancel dialog
//! and what keeps a slider drag off the wire.
//!
//! The draft is seeded from the core's projected configuration when the popup opens (or when that
//! configuration first arrives, if the popup opened before it), and is dropped on Cancel, on OK, and
//! whenever the popup stops belonging to its core.

use gpui::*;
use moon_ui::{MoonInputState, MoonSliderState};

use moon_core::util::fmt::{DecimalPolicy, parse_decimal};
use moon_core_settings::{CoreChangeSet, CoreConfig, FieldMask};

use moon_core::session::CoreId;

use crate::Backend;
use crate::shell::Shell;
use crate::shell::core_settings::{editors, resolve_core_settings_write};

/// Slider bounds `(minimum, maximum, step)` used by the popup's rows.
///
/// The wire carries plain numbers with no advertised range, so these bound the CONTROL, not the
/// value: nothing clamps what the core is sent beyond what the slider itself can reach.
pub(crate) const ERRORS_LEVEL_BOUNDS: (f32, f32, f32) = (1.0, 50.0, 1.0);
pub(crate) const PING_LEVEL_BOUNDS: (f32, f32, f32) = (100.0, 5000.0, 50.0);
/// Global take profit, as a positive percentage above entry.
pub(crate) const TAKE_PROFIT_BOUNDS: (f32, f32, f32) = (0.5, 100.0, 0.1);
/// Trailing stop, as a negative percentage below the peak.
pub(crate) const TRAILING_BOUNDS: (f32, f32, f32) = (-10.0, -0.1, 0.1);
/// V-Stop, as a negative whole percentage of BID volume.
pub(crate) const VSTOP_BOUNDS: (f32, f32, f32) = (-50.0, 0.0, 1.0);

/// Highest fixed-leverage multiplier any supported venue offers, applied when the page is sent.
const MAX_FIX_LEVERAGE: i32 = 125;

/// Parse a number the way every other numeric field in this terminal does, accepting the decimal
/// comma a Russian keyboard produces.
///
/// A non-finite value is REFUSED, not passed on: Rust parses "nan" and "inf" happily, and these
/// fields are thresholds the core compares against — a NaN one compares false to everything, which
/// turns a panic-sell or a watchdog off while the checkbox beside it still reads as on. There is no
/// second finiteness check between here and the wire.
pub(crate) fn parse_num(s: &str) -> Option<f64> {
    parse_decimal(s, DecimalPolicy::Finite)
        // Canonical zero. "-0" parses to `-0.0`, which the projection's `total_cmp` equality orders
        // BELOW `0.0` — so a core echoing a plain zero would never match the draft, and every OK on
        // that page would burn its retry budget. One place, rather than a special case in each of
        // the five hand-written comparisons downstream.
        .map(|v| if v == 0.0 { 0.0 } else { v })
}

/// Parse an `HH:MM` work-time boundary into minutes since midnight.
///
/// Returns `None` for anything that is not a valid time, so a half-typed value leaves the draft
/// alone instead of jumping the window to midnight on the way through "2".
pub(crate) fn parse_hhmm(s: &str) -> Option<u16> {
    let (h, m) = s.trim().split_once(':')?;
    let h: u16 = h.trim().parse().ok()?;
    let m: u16 = m.trim().parse().ok()?;
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Format minutes since midnight as `HH:MM`.
pub(crate) fn fmt_hhmm(minutes: u16) -> String {
    moon_core::util::time::format_hhmm(minutes)
}

impl Shell {
    /// Seed the draft from the core the popup belongs to.
    ///
    /// Returns `false` when that core has no configuration yet, which is the normal state for the
    /// first few seconds after connecting: the runtime is still fetching the full snapshot, and the
    /// tabs render their waiting placeholder until it lands.
    pub(super) fn seed_core_draft(&mut self, cx: &App) -> bool {
        let Some(core) = self.core_settings_target.map(|target| target.core) else {
            return false;
        };
        let Some(config) = self
            .backend
            .read(cx)
            .session
            .store()
            .core(core)
            .and_then(|d| d.core_config.clone())
        else {
            return false;
        };
        self.core_settings_seed = Some(config.clone());
        self.core_settings_draft = Some(config);
        self.core_settings_editors.reseeded();
        true
    }

    /// Apply one staged change to the draft, if a draft exists.
    ///
    /// A change arriving without a draft is dropped rather than creating one: a draft built from a
    /// single edited field would send defaults for every other field the projection covers.
    pub(crate) fn edit_core_draft(
        &mut self,
        apply: impl FnOnce(&mut CoreConfig),
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.core_settings_draft.as_mut() else {
            return;
        };
        let before = draft.clone();
        apply(draft);
        if *draft != before {
            cx.notify();
        }
    }

    /// Send the draft to the core the popup belongs to and close the popup, as Moonbot's OK does.
    pub(crate) fn commit_core_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Clicking a button does not blur a MoonInput in this codebase, so the blacklist editor's
        // Blur has NOT fired by the time OK runs: without this the popup would commit the text the
        // field held when it was last blurred and silently discard what the user just typed.
        self.stage_blacklist_text(cx);
        let (Some(draft), Some(seed)) = (
            self.core_settings_draft.as_ref(),
            self.core_settings_seed.as_ref(),
        ) else {
            return;
        };
        if !send_core_config(
            &self.backend,
            &self.group,
            self.core_settings_target,
            draft,
            seed,
            cx,
        ) {
            use moon_ui::{MoonNotification, MoonWindowExt as _};
            window.push_notification(
                MoonNotification::warning(rust_i18n::t!("core_settings.not_sent").to_string()),
                cx,
            );
            cx.notify();
            return;
        }
        self.close_core_settings_popup();
        cx.notify();
    }

    /// Re-seed an UNTOUCHED popup from the core's newest configuration.
    ///
    /// A write sends the whole projection, so a popup left open while a coin is blacklisted from
    /// the context menu (or a toolbar control moves) would put the old page back on OK. Re-seeding
    /// is safe only while the draft still equals what it was seeded with: once the user has changed
    /// anything, their edits outrank the core's newer values, and overwriting them mid-edit is the
    /// worse failure.
    ///
    /// Returns whether the draft was replaced, so the caller re-seeds the text editors bound to it
    /// — and ONLY then: writing them on every render would move the caret while the user types.
    pub(super) fn refresh_untouched_core_draft(&mut self, cx: &App) -> bool {
        let Some(core) = self.core_settings_target.map(|target| target.core) else {
            return false;
        };
        let untouched = match (&self.core_settings_draft, &self.core_settings_seed) {
            (Some(draft), Some(seed)) => draft == seed,
            _ => return false,
        };
        if !untouched {
            return false;
        }
        let latest = self
            .backend
            .read(cx)
            .session
            .store()
            .core(core)
            .and_then(|d| d.core_config.clone());
        let Some(latest) = latest else {
            return false;
        };
        if self.core_settings_seed.as_ref() == Some(&latest) {
            return false;
        }
        self.core_settings_seed = Some(latest.clone());
        self.core_settings_draft = Some(latest);
        self.core_settings_editors.reseeded();
        true
    }

    /// Discard the draft and close the popup, as Moonbot's Cancel does.
    pub(crate) fn cancel_core_draft(&mut self, cx: &mut Context<Self>) {
        self.close_core_settings_popup();
        cx.notify();
    }

    /// Retained editor for one row, through the store both faces of the gear share.
    pub(crate) fn core_settings_input(
        &mut self,
        id: &'static str,
        value: String,
        stage: fn(&mut CoreConfig, &str),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<MoonInputState> {
        editors::input_state(self, id, value, stage, window, cx)
    }

    /// Retained slider for one row, through the store both faces of the gear share.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn core_settings_slider(
        &mut self,
        id: &'static str,
        bounds: (f32, f32, f32),
        value: f32,
        stage: fn(&mut CoreConfig, f32),
        mirror: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<MoonSliderState> {
        editors::slider_state(self, id, bounds, value, stage, mirror, window, cx)
    }
}

impl editors::CoreDraftHost for Shell {
    fn editors(&mut self) -> &mut editors::EditorStore {
        &mut self.core_settings_editors
    }

    fn stage_draft(
        &mut self,
        _id: &'static str,
        apply: impl Fn(&mut CoreConfig),
        cx: &mut Context<Self>,
    ) {
        self.edit_core_draft(apply, cx);
    }

    fn editor_window(&self) -> AnyWindowHandle {
        self.window_handle
    }
}

/// Send one staged page to the core it was seeded from, as Moonbot's OK does.
///
pub(crate) fn send_core_config(
    backend: &Entity<Backend>,
    group: &str,
    seeded: Option<super::CoreSettingsTarget>,
    draft: &CoreConfig,
    seed: &CoreConfig,
    cx: &App,
) -> bool {
    let b = backend.read(cx);
    let Some(core) = resolve_core_settings_write(seeded, b, group) else {
        return false;
    };
    if draft == seed {
        return true;
    }
    let Some(live) = b
        .session
        .store()
        .core(core)
        .and_then(|d| d.live_core_config())
    else {
        return false;
    };
    let (page, mask) = popup_edits(seed, draft, live);
    mask == FieldMask::EMPTY || send_core_config_to(b, core, page, live, mask)
}

/// Carry only what this editor changed onto the latest live page. The shared
/// multi-core field table intentionally excludes the single-core leverage area.
pub(super) fn popup_edits(
    seed: &CoreConfig,
    draft: &CoreConfig,
    live: &CoreConfig,
) -> (CoreConfig, FieldMask) {
    let mut changes = CoreChangeSet::default();
    changes.seed(seed);
    changes.note_edit(draft, seed);
    let mut page = live.clone();
    changes.overlay(&mut page);
    let mut mask = changes.mask();
    if draft.leverage != seed.leverage {
        let (old, new, dst) = (&seed.leverage, &draft.leverage, &mut page.leverage);
        // These two checkboxes are mutually exclusive, even if neither was on at open.
        if (new.auto_isolated, new.auto_cross) != (old.auto_isolated, old.auto_cross) {
            dst.auto_isolated = new.auto_isolated;
            dst.auto_cross = new.auto_cross;
        }
        if new.tlg_report != old.tlg_report {
            dst.tlg_report = new.tlg_report;
        }
        if new.auto_max_order != old.auto_max_order {
            dst.auto_max_order = new.auto_max_order;
        }
        if new.auto_lev_up != old.auto_lev_up {
            dst.auto_lev_up = new.auto_lev_up;
        }
        if new.auto_fix_lev != old.auto_fix_lev {
            dst.auto_fix_lev = new.auto_fix_lev;
        }
        if new.fix_lev != old.fix_lev {
            dst.fix_lev = new.fix_lev;
        }
        if new.lev_control != old.lev_control {
            dst.lev_control.clone_from(&new.lev_control);
        }
        mask = mask.with_leverage();
    }
    (page, mask)
}

/// Send one projection to one named core.
///
/// Shared by [`send_core_config`] and by [`crate::core_expert`]'s window, whose cores are picked in
/// a list rather than resolved from the group — so the active-core guard is the caller's business
/// and everything the two sends must agree on lives here once: the leverage clamp, the section
/// mask, and the client-side halves of the two delta filters.
///
/// Args:
///     b: Application state holding the session the page travels through.
///     core: Core the page is written to.
///     draft: The page, taken by value because the leverage clamp below rewrites it.
///     seeded_from: The page `draft` was built on — the popup's seed, the expert window's latest
///         live page before its staged fields were laid over. What the surface's user actually
///         changed is `draft` against this; the blacklist send below needs exactly that.
///     sections: Which areas of `draft` this write may touch; see [`FieldMask`].
///
/// Returns:
///     Whether the page reached the session for that core.
pub(crate) fn send_core_config_to(
    b: &Backend,
    core: CoreId,
    mut draft: CoreConfig,
    seeded_from: &CoreConfig,
    sections: FieldMask,
) -> bool {
    // One clamp for the whole page, here rather than per keystroke: the exchange refuses a
    // non-positive multiplier and no supported venue offers more than 125x, but clamping while the
    // user types would make the field disagree with what OK sends.
    //
    // The one value spared is an untouched 0: `fix_lev` defaults to 0 on the wire and 0 is the
    // "none chosen" value gated by `auto_fix_lev`, so clamping THAT would rewrite the core's 0 to 1
    // on every OK — including one pressed on a surface drawing no leverage control at all. Anything
    // a user actually typed is still bounded here, which is the only place it is bounded:
    // `general::field_specs`' editor is deliberately unclamped so mid-typing digits do not fight
    // the field.
    if draft.leverage.auto_fix_lev || draft.leverage.fix_lev != 0 {
        draft.leverage.fix_lev = draft.leverage.fix_lev.clamp(1, MAX_FIX_LEVERAGE);
    }
    // Each surface supplies the mask of its actual edits.
    // Read before the page is handed over, so the send below can consume it without a clone of the
    // whole projection. Only meaningful when this write names `general`: the value is the surface's
    // own copy of that section, frozen when it was seeded, and applying it from a mask that does not
    // carry the section would set the CLIENT half from a stale number while the core kept the newer
    // one — the two halves of one filter, disagreeing.
    let exclude = sections
        .writes_general()
        .then_some(draft.general.exclude_blacklisted_from_deltas);
    // The same for the trade-derived deltas, under its own area for the same reason: the value is
    // this surface's frozen copy, and a mask that does not carry the area must not set the client
    // half from it.
    let by_trades = sections
        .writes_order_rules()
        .then_some(draft.order_rules.deltas_by_trades);
    // The global blacklist goes out through the COMPACT channel (`TClientSettingsCommand`), ahead
    // of the page. Measured on a live core on 2026-09-13 (`docs-internal/
    // proto_global_blacklist_shared_config.md`): the safe-share packet the page travels in updates
    // the text the core echoes back, and nothing else — the per-market "blacklisted" flag its
    // strategies read is rebuilt only by the compact command or by an edit in the core's own
    // window, so a coin removed here alone stayed blocked until someone touched the list there.
    // This is the list's ONE writer: the safe-share applier preserves the two fields from the
    // retained snapshot. Issued FIRST, because the safe-share queue waits for the
    // compact one to be echoed before it builds that packet from the retained snapshot — the
    // reverse order would let the page carry the pre-edit text out.
    //
    // Only when THIS surface changed the list. The page is frozen from the moment its user touches
    // any field, and the list is a whole string: an OK on the leverage row would otherwise carry
    // the frozen list out and undo a coin the context menu, a second terminal or the core's own
    // Telegram bot put there in the meantime. Judged against the page the surface was built from,
    // not against the core's newest snapshot: against the latter a concurrent change would read as
    // "differs" and be sent back, the exact revert this guards against.
    if sections.writes_general()
        && (draft.general.blacklist_on != seeded_from.general.blacklist_on
            || draft.general.blacklist_text != seeded_from.general.blacklist_text)
        && let Err(error) = b.session.set_blacklist(
            core,
            draft.general.blacklist_on,
            draft.general.blacklist_text.clone(),
        )
    {
        log::warn!("blacklist send failed: {error:#}");
        return false;
    }
    if let Err(error) = b.session.edit_core_config(core, draft, sections) {
        // The page never reached the session. Reporting success here is what would let a caller
        // close on it.
        log::warn!("core config edit failed: {error:#}");
        return false;
    }
    // The blacklist-delta filter has a client-side half that moonproto applies to its own retained
    // analytics: the core's copy alone would leave this terminal's deltas unchanged until a
    // restart. Issued only after the page went out, so the two halves cannot diverge the other way
    // — this terminal filtering deltas the core was never told about. Nothing is cached for it here:
    // the checkbox reads the core's own value out of the draft.
    if let Some(exclude) = exclude
        && let Err(error) = b.session.set_exclude_blacklisted_delta(core, exclude)
    {
        log::warn!("exclude delta failed: {error:#}");
    }
    // moonproto keeps its own copy of this one too: the core's alone would leave this terminal's
    // retained short deltas in candle mode until a restart, disagreeing with the core it mirrors.
    if let Some(by_trades) = by_trades
        && let Err(error) = b.session.set_deltas_by_trades(core, by_trades)
    {
        log::warn!("deltas by trades failed: {error:#}");
    }
    true
}
