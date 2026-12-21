//! Terminal-specific chrome composition over MoonPalette primitives.
//!
//! This is an adapter layer, not a reusable MoonPalette control: it knows about
//! Backend actions and MoonTerminal header content, while generic visuals still
//! come from MoonPalette tokens/components.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonVariant, MoonMenuItem, MoonPalette, MoonPopover,
    MoonPopoverPlacement, MoonPopupMenu, MoonRect, MoonSelectorPill, MoonSelectorSegment, MoonSize,
    MoonTag, MoonWindowFrame, h_flex,
};
use rust_i18n::t;

use moon_core::config::WorkspaceMode;
use moon_core::feed::ConnStatus;
use moon_core::session::BalanceState;
use moon_core::util::fmt;

use crate::chrome::lite::{LiteControl, LiteView};
use crate::shell::Shell;
use crate::{Backend, design};

mod preview;
mod update_button;

pub(crate) use preview::{lite_preview, preview_balance_tip};

/// The header gear's trigger, built once for both faces it can open.
///
/// The two branches that use it are structurally different — one is a `MoonPopover`'s trigger, the
/// other a plain button — but the button itself must be the SAME: an icon that changed with the
/// preference would read as a different control rather than the same one behaving differently. The
/// tooltip names the thing it opens (core settings), not the face it opens it in — that stays
/// right whichever branch is live.
fn gear_trigger() -> MoonButton {
    MoonButton::new("core-gear")
        .leading_icon(MoonButtonIconSlot::new("icons/settings-2.svg"))
        .variant(MoonButtonVariant::Panel)
        .tooltip(t!("core_settings.title").to_string())
}

/// Compose the terminal header for one group from the current backend and shell state.
///
/// `chrome_width` is the window width and controls priority-based ticker collapse on narrow windows.
///
/// The row fills itself, because the group window's root paints nothing: `shell_high` under the
/// Flat skin, and under Facet the upper half of a top-lit band that the toolbar row completes.
///
/// Args:
///     group: Group whose header is being rendered.
///     backend: Backend providing core, balance, and ticker state.
///     updater: Process-wide stable update state.
///     shell: Shell owning controlled header popovers and window actions.
///     ticker_sel: Optional core and market selected for the ticker readout.
///     core_selector_open: Whether the active-core selector is open.
///     market_open: Whether the market badge's picker (currency or deployer) is open.
///     core_settings_open: Whether the core-settings popover is open.
///     core_settings_content: Lazily built content for the open core-settings popover.
///     quiet_settings_open: Whether the quiet-mode ("sleep") settings popover is open.
///     quiet_settings_content: Lazily built content for the open quiet-mode popover.
///     lite_settings_open: Whether the window preset popover is open.
///     lite_settings_content: Lazily built content for the open preset popover.
///     lite: This frame's Lite view: which controls are drawn and which one flashes.
///     strat_room: Width the previous frame laid the manual-strategy stretch out at
///         ([`strat_room_row`]), `None` before the first layout.
///     chrome_width: Current window width used for responsive ticker visibility.
///     p: Active palette.
///     cx: Application context used to read state and build elements.
///
/// Returns:
///     The complete terminal header element.
#[allow(clippy::too_many_arguments)]
pub fn header(
    group: &str,
    backend: Entity<Backend>,
    updater: Entity<crate::update::UpdateController>,
    shell: Entity<Shell>,
    ticker_sel: Option<(moon_core::session::CoreId, String)>,
    workspace_mode_open: bool,
    core_selector_open: bool,
    market_open: bool,
    core_settings_open: bool,
    core_settings_content: Option<AnyElement>,
    quiet_settings_open: bool,
    quiet_settings_content: Option<AnyElement>,
    lite_settings_open: bool,
    lite_settings_content: Option<AnyElement>,
    lite: &LiteView,
    strat_slot_menu: Option<(moon_core::session::CoreId, usize)>,
    strat_slots_open: bool,
    strat_room: Option<f32>,
    chrome_width: f32,
    p: MoonPalette,
    cx: &App,
) -> impl IntoElement {
    // Balance of the group's active trade core (server-side USDT figures). Rendered only when
    // the store classifies it as usable: no core, no snapshot yet, an invalid valuation, or a
    // scope that names no single account all mean the amount is unknown, and printing 0.00 there
    // would state an empty account as fact.
    //
    // The scope check comes FIRST and is not a privacy nicety: `active_trade_core` falls through
    // to the group's first core in the Auto workspace Overview, so without it this row prints ONE
    // arbitrary server's money directly beside a pill that reads "the whole group".
    //
    // `overview` is resolved ONCE here and threaded to every per-core element of this row —
    // the balance figure, the manual-strategy cluster and the core-settings gear — because all
    // three describe ONE account and mean nothing for the whole group. In Overview the row drops
    // them outright, separators included, rather than drawing a dash and a switch that address a
    // server the pill beside them does not name; the Assets panel owns the real cross-core total,
    // on a surface that says so, and stays reachable through its dock tab. Re-reading the backend
    // per element would let the three drift apart.
    //
    // The emulator/real tag shares this same `scoped_core`: fetching `emu_mode` through a
    // helper that calls `active_trade_core` first would read that arbitrary core even when the
    // helper then discards it.
    // `expert_settings` — which face the gear opens — is resolved in the SAME borrow as `overview`
    // because both decide that one element: read apart, one repaint could draw the popover trigger
    // over a state the other half no longer agrees with.
    let (overview, scoped, balance, trade_emu, expert_settings) = {
        let b = backend.read(cx);
        let overview = b.is_auto_overview_scope(group);
        let scoped_core = if overview {
            None
        } else {
            b.active_trade_core(group)
        };
        let (balance, trade_emu) = scoped_readouts(b, scoped_core);
        (
            overview,
            scoped_core,
            balance,
            trade_emu,
            b.core_settings_expert(),
        )
    };
    // The manual-strategy cluster is absent when the group has no active trade core or that core
    // has no Manual-kind strategies; its separator goes with it rather than fencing off empty space.
    //
    // Overview is gated HERE rather than inside the control, so the function keeps its one meaning
    // — "this core's manual strategies" — and every caller decides for itself whether it has a
    // core to speak for. It cannot answer `None` on its own: it resolves through
    // `Backend::active_trade_core`, whose Overview fallback returns the group's FIRST core.
    let manual = (!overview)
        .then(|| {
            crate::controls::manual_strategy_controls(
                group,
                &backend,
                &shell,
                strat_slot_menu,
                strat_slots_open,
                strat_room,
                p,
                cx,
            )
        })
        .flatten()
        // Lite may hide the cluster. Filtered here rather than folded into the Overview gate above
        // only because that gate's exact shape is pinned by a contract test; in Lite the cluster
        // is therefore built at the header's own (gated) cadence and dropped.
        .filter(|_| lite.shows(LiteControl::ManualStrategy))
        .map(|ms| lite.mark(LiteControl::ManualStrategy, ms, cx));
    let room_shell = shell.clone();
    let show_gear = chrome_width >= design::font_w(cx, 520.) && lite.shows(LiteControl::CoreGear);
    h_flex()
        .w_full()
        // Keep the drawn chrome on the same tier-derived height as the window drag overlay at all
        // three densities; the old agreement existed only at Compact.
        .h(design::header_height_px(cx))
        .flex_none()
        .pl(design::ui_px(cx, design::titlebar_leading_inset()))
        .pr(design::ui_px(cx, design::HEADER_PAD_X))
        // One spacing rule across BOTH chrome strips — see `design::CHROME_GAP`: 8px inside a
        // group, 8px + rule + 8px between groups. The brand cluster uses the same token
        // internally, so the seams line up.
        .gap(design::ui_px(cx, design::CHROME_GAP))
        .bg(rgb(p.shell_high))
        // Facet skin: the header is the upper half of one top-lit band whose lower half is the
        // toolbar. Still opaque — the group window's root paints no fill behind this row.
        // The band also carries the window's ambient light, which a tool window has in its
        // backdrop; the layer goes in first, so the row's contents paint over it.
        .when(design::is_facet(cx), |row| {
            row.relative()
                .bg(design::facet_header_fill(p))
                .child(design::facet_band_lights(design::FacetBandRow::Header, cx))
        })
        // The brand carries its OWN trailing separator, so the groups below add only the seams
        // after them. Its wordmark is the FIRST thing this row gives up on a narrow window
        // (`design::header_wordmark_visible`), and the space goes to the readouts that carry
        // information. The plane icon stays at every width: this region sizes to its content, so
        // dropping the whole lockup left a zero-width drag target and a narrow window nothing to
        // grab (#1082).
        //
        // The cluster is assembled here rather than through `MoonWindowFrame::brand_cluster`,
        // which draws MoonUI's own Moonbot lockup: the terminal ships the MoonTerminal one from
        // `assets/brand`. Only the drag handle comes from the frame — that region is what makes
        // the titlebar grabbable, and `brand_cluster` is nothing more than that handle plus the
        // two children added below, at the same `CHROME_GAP` and the same rule height. The rule
        // itself is `chrome_divider`, not MoonUI's fainter `border` copy of it: owning the cluster
        // means this seam answers to the same contrast rule as every other seam in the row.
        .child(
            MoonWindowFrame::main("terminal-header-brand-drag", 0.0)
                .drag_handle()
                .flex()
                .items_center()
                .gap(design::ui_px(cx, design::CHROME_GAP))
                .map(|cluster| {
                    if design::header_wordmark_visible(cx, chrome_width) {
                        cluster.child(design::header_logo(cx))
                    } else {
                        cluster.child(design::header_mark(cx))
                    }
                })
                .child(design::chrome_divider(cx, p))
                .flex_none()
                .h_full(),
        )
        // Workspace mode is fixed chrome rather than dock content, so it remains reachable while
        // Auto independently controls which dock operations are allowed.
        .child(
            design::chrome_section(cx)
                .child(lite.mark(
                    LiteControl::WorkspaceMode,
                    workspace_mode_selector(
                        group,
                        &backend,
                        shell.clone(),
                        workspace_mode_open,
                        p,
                        cx,
                    ),
                    cx,
                ))
                .child(lite.mark_target(
                    crate::tour::TourTarget::Presets,
                    crate::chrome::lite::header_preset_picker(
                        shell.clone(),
                        crate::shell::lite_popup::active_name(backend.read(cx), group),
                        backend.read(cx).presets.highlight_picker,
                        lite_settings_open,
                        lite_settings_content,
                        chrome_width,
                        cx,
                    ),
                    cx,
                )),
        )
        .child(design::chrome_divider(cx, p))
        // Active trade core leads the trading context after the workspace preset. Balance, manual
        // strategy, and ticker all read through it. Interactive widgets are never a drag zone.
        .child(
            design::chrome_section(cx)
                // Never hidden by Lite, so not a Lite control: it is the core a newcomer trades on.
                .child(core_selector(
                    group,
                    &backend,
                    shell.clone(),
                    core_selector_open,
                    chrome_width,
                    p,
                    cx,
                ))
                // The core's book and settlement token, as MoonBot's button beside the exchange
                // name names them (#855); a picker on a core that offers several quote currencies
                // (MoonBot 7.73 N11) or a Hyperliquid futures core listing several deployers
                // (N13). It reads the same `scoped_core` as the balance, so Overview draws none.
                .children(
                    (chrome_width >= design::font_w(cx, 640.)
                        && lite.shows(LiteControl::MarketBadge))
                    .then(|| {
                        crate::chrome::market_badge::market_badge(
                            scoped,
                            &backend,
                            shell.clone(),
                            market_open,
                            p,
                            cx,
                        )
                    })
                    .flatten()
                    .map(|badge| lite.mark(LiteControl::MarketBadge, badge, cx)),
                )
                // Never hidden by Lite either: whether this core trades real money.
                .children(header_trade_mode_tag(trade_emu))
                // The gear edits ONE core's `CoreConfig`, so it goes with the rest of the
                // per-core cluster in Overview. `Shell::reconcile_core_settings_popup` closes an
                // already-open popup on the same predicate: without that, the state would stay
                // open behind a button that is no longer drawn and the popup would reappear the
                // moment a core is selected again.
                // Expert mode replaces the popover with a plain button opening the full Moonbot
                // settings window (`crate::core_expert`). The two faces cannot both be live: the
                // expert window owns its own draft of the same page, and a popup staged beside it
                // would give one core two pending pages with no rule for which OK wins.
                .children(
                    (!overview && expert_settings && show_gear)
                        .then(|| {
                            let backend = backend.clone();
                            let group = group.to_string();
                            gear_trigger()
                                .on_click(move |_, window, cx| {
                                    let owner_display =
                                        crate::window::windowing::window_display_id(window, cx);
                                    crate::core_expert::open(
                                        backend.clone(),
                                        Some(window.window_handle()),
                                        owner_display,
                                        group.clone(),
                                        cx,
                                    );
                                })
                                .render()
                        })
                        .map(|gear| lite.mark(LiteControl::CoreGear, gear, cx)),
                )
                .children(
                    (!overview && !expert_settings && show_gear)
                        .then(|| {
                            let shell = shell.clone();
                            header_gear_popover(
                                "core-gear",
                                MoonPopoverPlacement::BottomStart,
                                crate::shell::core_settings_popup::CONTENT_W,
                                core_settings_open,
                                core_settings_content,
                                gear_trigger().render(),
                                move |open, window, cx| {
                                    shell.update(cx, |s, cx| {
                                        s.set_core_settings_open(open, window, cx)
                                    });
                                },
                            )
                            // The alert-sound pickers on the General tab are `MoonDropdown`s, whose menus
                            // paint in their OWN deferred layers outside this popover's box; the bounds-
                            // based `on_mouse_down_out` runs in the CAPTURE phase, so the click that picks
                            // a sound would read as "outside" and shut the popup before the pick landed.
                            // Until MoonUI suppresses that (the Popover entry in docs-internal/FORK_BUGS.md)
                            // outside-click dismissal has to be off here — the same trade the detects,
                            // core-status, tuner and chart-label popups already make. Cancel, OK and the
                            // gear itself are the dismissal paths, and this popup has all three.
                            .close_on_content_click(false)
                            .overlay_closable(false)
                        })
                        .map(|gear| lite.mark(LiteControl::CoreGear, gear, cx)),
                ),
        )
        // The figure names ONE account, so the divider is gated with it rather than separately —
        // hiding the label alone would leave a rule fencing off nothing, the same coupling the
        // manual cluster below already makes.
        .when(
            !overview
                && chrome_width >= design::font_w(cx, 760.)
                && lite.shows(LiteControl::Balance),
            |row| {
                row.child(design::chrome_divider(cx, p)).child(lite.mark(
                    LiteControl::Balance,
                    balance_label(
                        group.to_string(),
                        backend.clone(),
                        balance,
                        design::header_balance_total_visible(cx, chrome_width),
                        p,
                        cx,
                    ),
                    cx,
                ))
            },
        )
        // Shrinkable: the strategy summary inside truncates, so a long one yields space to the
        // right-hand readouts instead of pushing them off the window.
        .child(strat_room_row(
            manual.map(|ms| {
                h_flex()
                    .min_w_0()
                    .gap(design::ui_px(cx, design::CHROME_GAP))
                    .items_center()
                    .child(design::chrome_divider(cx, p))
                    .child(ms)
                    .into_any_element()
            }),
            // A dual role, both required: this is BOTH the `flex_1` spacer that pins the cluster
            // after it (ticker, clock, window buttons) to the right edge, AND the region that
            // drags the window by the empty part of the header. Swapping it for a plain
            // `div().flex_1()` looks like a harmless simplification but silently removes dragging.
            MoonWindowFrame::main("terminal-header-spacer-drag", 0.0)
                .drag_handle()
                .h_full()
                .flex_1()
                .min_w_0()
                .flex(),
            move |room, window, cx| {
                if room_shell.update(cx, |shell, _| shell.set_header_strat_room(room)) {
                    let shell = room_shell.clone();
                    window.on_next_frame(move |_, cx| shell.update(cx, |_, cx| cx.notify()));
                }
            },
            cx,
        ))
        // The updater is a separate pre-ticker cluster: its coupled divider appears only with the
        // button, preserving the right-edge ticker offset and leaving no empty separator. Being a
        // rigid section outside `strat_room_row`, its CURRENT label is already out of the room the
        // strategy buttons measure (#1191).
        .when(chrome_width >= design::font_w(cx, 640.), |row| {
            row.children(update_button::update_cluster(&updater, p, cx))
        })
        // The right edge holds the rate ticker, sleep, clock and window controls.
        .child(
            design::chrome_section(cx)
                .children(ambient_readouts(
                    group,
                    ticker_sel,
                    &backend,
                    shell,
                    quiet_settings_open,
                    quiet_settings_content,
                    lite,
                    chrome_width,
                    p,
                    cx,
                ))
                .when(design::show_custom_window_controls(), |this| {
                    this.child(
                        MoonWindowFrame::main("terminal-header-controls", 0.0)
                            .show_controls(true)
                            .visual_controls(cx),
                    )
                }),
        )
}

/// The balance figure and the emulator/real flag of the header's scoped core.
///
/// Shared by the header and the Lite popup's previews, so a preview prints the very figure the
/// header does. `scoped_core` must already be Overview-gated by the caller (see `header`).
///
/// Returns:
///     The balance only when the store classifies it as usable, and the trade mode only when a
///     settings snapshot exists — `None` must not render as Real.
fn scoped_readouts(
    b: &Backend,
    scoped_core: Option<moon_core::session::CoreId>,
) -> (Option<(BalanceState, f64, f64)>, Option<bool>) {
    let core = scoped_core.and_then(|c| b.session.store().core(c));
    let balance = core
        .map(|cd| {
            (
                cd.balance_state(),
                cd.assets.global.free_usdt,
                cd.assets.global.total_usdt,
            )
        })
        .filter(|(state, ..)| state.has_value());
    let trade_emu = core
        .and_then(|cd| cd.client_settings.as_ref())
        .map(|cs| cs.emu_mode);
    (balance, trade_emu)
}

/// Which of the header's right-hand readouts this frame draws.
///
/// ONE answer for the header that draws them and for `shell::ticker`, which positions the ticker
/// popup by hand-summing everything that stands to the ticker's right: split, the popup would open
/// under the wrong element the moment Lite hid the clock or the sleep cluster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AmbientShown {
    /// The rate ticker: fits the window AND Lite draws it.
    pub ticker: bool,
    /// The sleep cluster: Lite draws it (width never takes it).
    pub quiet: bool,
    /// The clock: fits the window AND Lite draws it.
    pub clock: bool,
}

impl AmbientShown {
    /// Resolve the three for one frame.
    ///
    /// Args:
    ///     lite: This frame's Lite view.
    ///     chrome_width: Window width, for the width predicates of `design::window`.
    ///     cx: Application context for the font-scaled thresholds.
    pub(crate) fn of(lite: &LiteView, chrome_width: f32, cx: &App) -> Self {
        Self {
            ticker: design::ticker_visible(cx, chrome_width) && lite.shows(LiteControl::Ticker),
            quiet: chrome_width >= design::font_w(cx, 640.) && lite.shows(LiteControl::Quiet),
            clock: design::header_clock_visible(cx, chrome_width) && lite.shows(LiteControl::Clock),
        }
    }
}

/// Join the visible ticker, sleep cluster and clock with one rule between neighbours.
///
/// Args:
///     group: Group whose header is drawn.
///     ticker_sel: Core and market the ticker reads.
///     backend: Shared terminal state.
///     shell: Shell owning the popups.
///     quiet_settings_open: Whether the sleep popover is open.
///     quiet_settings_content: Its lazily built content.
///     lite: This frame's Lite view.
///     chrome_width: Window width.
///     p: Active palette.
///     cx: Application context.
///
/// Returns:
///     The readouts and their rules, in order.
#[allow(clippy::too_many_arguments)]
fn ambient_readouts(
    group: &str,
    ticker_sel: Option<(moon_core::session::CoreId, String)>,
    backend: &Entity<Backend>,
    shell: Entity<Shell>,
    quiet_settings_open: bool,
    quiet_settings_content: Option<AnyElement>,
    lite: &LiteView,
    chrome_width: f32,
    p: MoonPalette,
    cx: &App,
) -> Vec<AnyElement> {
    let shown = AmbientShown::of(lite, chrome_width, cx);
    let mut readouts: Vec<AnyElement> = Vec::with_capacity(3);
    // Rate ticker (configurable): "1 BTC = 61 333$ 1h +0.1% 24h +2.0%". Its popup is positioned
    // by hand in `shell::ticker` from the window's right edge inward, so it has to account for
    // EVERYTHING standing to the ticker's right — the rules, the sleep cluster, the clock,
    // the gaps, and the window controls. Move or resize anything in this cluster and that offset must
    // follow; both read `AmbientShown`.
    if shown.ticker {
        readouts.push(lite.mark(
            LiteControl::Ticker,
            ticker_readout(
                group.to_string(),
                ticker_sel,
                design::ticker_deltas_visible(cx, chrome_width),
                backend,
                shell.clone(),
                p,
                cx,
            ),
            cx,
        ));
    }
    // Quiet mode ("sleep"): the toggle plus its settings gear, between the rate and the clock. It
    // renders at an explicit width (`chrome::quiet::header_quiet_width`) that the ticker popup's
    // offset reuses, so the two cannot drift.
    if shown.quiet {
        readouts.push(lite.mark(
            LiteControl::Quiet,
            crate::chrome::quiet::header_quiet_cluster(
                backend,
                shell.clone(),
                quiet_settings_open,
                quiet_settings_content,
                p,
                cx,
            ),
            cx,
        ));
    }
    // The selected zone's clock with a city code or system abbreviation; clicking opens the
    // picker. Its MoonPopover is anchored to this trigger, so unlike the ticker it needs no offset
    // arithmetic. Last of the ambient readouts to yield space — by the width it goes, the ticker
    // whose popup offset counts it is already gone. Rules are joined only BETWEEN readouts, so
    // none ever ends the row or fences off a hidden one.
    if shown.clock {
        readouts.push(lite.mark(
            LiteControl::Clock,
            crate::chrome::clock::header_clock(backend, p, cx),
            cx,
        ));
    }
    let mut row: Vec<AnyElement> = Vec::with_capacity(readouts.len() * 2);
    for (index, readout) in readouts.into_iter().enumerate() {
        if index > 0 {
            row.push(design::chrome_divider(cx, p).into_any_element());
        }
        row.push(readout);
    }
    row
}

/// The header's one stretchable stretch: the manual-strategy cluster, then the drag spacer.
///
/// Every other section of the header row is rigid (`flex_none`), so this `flex_1` box is laid out
/// at exactly what they leave — a width that does not depend on its own content: a zero flex basis
/// and a zero minimum width on the box, and a shrinkable holder around the cluster, so an
/// overflowing row overflows its holder instead of pushing the spacer out and being measured as
/// room. After layout it reports that width through `on_room`, and the strategy buttons fit
/// themselves against it on the next frame (`controls::manual_strat`).
///
/// It replaces a flat reservation for "the rest of the header" that the buttons used to subtract
/// from the window width. That number could only be kept right by hand, and once a section was added
/// beside it (the market badge, #1561) the buttons were budgeted room the header had already spent
/// and drew over the ticker, the sleep switch and the clock.
///
/// Args:
///     manual: The manual-strategy cluster with its leading divider, absent when there is none.
///     spacer: The drag spacer that pins the right-hand cluster to the window edge.
///     on_room: Receives the laid-out width, in logical pixels, after every prepaint, with the
///         window so it can schedule the next frame.
///     cx: Application context for the shared header gap.
///
/// Returns:
///     The stretch, holding the cluster and the spacer at the header's own gap.
fn strat_room_row(
    manual: Option<AnyElement>,
    spacer: impl IntoElement,
    on_room: impl Fn(f32, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    h_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .gap(design::ui_px(cx, design::CHROME_GAP))
        .on_children_prepainted(move |children, window, cx| {
            if let (Some(first), Some(last)) = (children.first(), children.last()) {
                on_room((last.right() - first.left()).as_f32(), window, cx);
            }
        })
        .children(manual.map(|cluster| h_flex().min_w_0().child(cluster)))
        .child(spacer)
}

/// Header badge for the visible core's emulator vs real trading mode.
///
/// Sleep and Live already occupy chrome; emulator/real used to live only inside the
/// core-settings popover (the checkbox plus the amber banner). This tag sits in the core
/// cluster so it tracks the same core the pill names. It is a readout, not a toggle:
/// changing `emu_mode` stays in the gear popover, next to the existing warning.
///
/// `emu_mode` is already Overview-gated by the caller (`header` shares `scoped_core` with
/// the balance figure). `None` is a missing settings snapshot and must not render as Real.
pub(super) fn header_trade_mode_tag(emu_mode: Option<bool>) -> Option<AnyElement> {
    let emu = emu_mode?;
    let (label, tip) = if emu {
        (
            t!("header.trade_emu").to_string(),
            t!("header.trade_emu_tip").to_string(),
        )
    } else {
        (
            t!("header.trade_real").to_string(),
            t!("header.trade_real_tip").to_string(),
        )
    };
    let tag = if emu {
        MoonTag::warning().label(label)
    } else {
        MoonTag::new().label(label)
    };
    Some(
        div()
            .id("header-trade-mode")
            .flex_none()
            .tooltip(crate::panels::common::text_tooltip(tip))
            .child(tag)
            .into_any_element(),
    )
}

/// Use the pill's own surface with a centered label and dropdown glyph in normal flow.
/// Fixed caret offsets would move the glyph above the baseline as the control tier changes.
pub(super) fn workspace_pill(id: &'static str, label: String, p: MoonPalette, cx: &App) -> Div {
    let metrics = design::CONTROL_TIER.control_metrics();
    h_flex()
        .debug_selector(move || id.into())
        .relative()
        .flex_none()
        .items_center()
        .h(design::action_control_h_px(cx))
        .px(design::ui_px(cx, metrics.pad_x))
        .gap(design::ui_px(cx, MoonSize::Xs.control_metrics().gap))
        .child(
            div().absolute().inset_0().flex().flex_col().child(
                MoonSelectorPill::new(id)
                    .height(metrics.height)
                    .radius(metrics.height / 2.)
                    .padding(0., 0.)
                    .caret(false),
            ),
        )
        .child(
            div()
                .debug_selector(move || format!("{id}-label"))
                .flex_none()
                .whitespace_nowrap()
                .font_family(design::mono())
                .font_weight(FontWeight::MEDIUM)
                .text_size(design::t_body(cx))
                .line_height(design::ui_px(cx, metrics.line_height))
                .text_color(rgb(p.text))
                .child(label),
        )
        .child(
            h_flex()
                .debug_selector(move || format!("{id}-caret"))
                .flex_none()
                .child(
                    moon_ui::MoonDisclosure::glyph(false)
                        .direction(moon_ui::MoonDisclosureDirection::DownUp)
                        .size(moon_ui::MoonButtonSize::tier_icon_size(MoonSize::Xs)),
                ),
        )
}

/// Build the persisted workspace-mode control as a compact two-item picker.
///
/// AUTO and MANUAL are two full modes rather than the two positions of one switch, so the header
/// NAMES the current mode and lists both instead of showing a single labeled toggle: a toggle
/// leaves the mode it is not showing unnamed, which is exactly the fact a user picking between two
/// workspaces needs. Only the naming moved — `WorkspaceMode` and everything persisted under it are
/// unchanged, and selection still writes through the same `Backend::set_workspace_mode` authority.
///
/// Built on the same `MoonSelectorPill` + controlled `MoonPopover` pair as [`core_selector`], with
/// its open state on `Shell`, rather than on `MoonDropdown`: on macOS the dropdown in this header
/// did nothing when used while the core selector beside it worked, so the mode control runs
/// through the one popup path this header has proven on every platform. Each label takes
/// its natural width so both pickers have the same padding and caret gap.
///
/// Args:
///     group: Group whose preset is selected.
///     backend: Shared persisted workspace authority.
///     shell: Shell that owns the picker's open state.
///     open: Whether the picker menu is currently open.
///     p: Active palette for the trigger label.
///     cx: Application context used to read the controlled mode.
///
/// Returns:
///     The header mode picker; a pick publishes through `WorkspaceRevision` and closes the menu.
fn workspace_mode_selector(
    group: &str,
    backend: &Entity<Backend>,
    shell: Entity<Shell>,
    open: bool,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    let mode = backend.read(cx).workspace_mode(group);
    let auto = mode == WorkspaceMode::AutoTrading;
    let auto_label = t!("workspace.mode.auto").to_string();
    let manual_label = t!("workspace.mode.classic").to_string();
    let menu_auto_label = t!("workspace.mode.auto_item").to_string();
    let menu_manual_label = t!("workspace.mode.classic_item").to_string();
    let (label, tooltip) = if auto {
        (
            auto_label.clone(),
            t!("workspace.mode.auto_tip").to_string(),
        )
    } else {
        (
            manual_label.clone(),
            t!("workspace.mode.classic_tip").to_string(),
        )
    };
    let backend = backend.clone();
    let group = group.to_string();
    let item_shell = shell.clone();
    let items = crate::panels::radio_items(
        [
            (
                WorkspaceMode::AutoTrading,
                "header-workspace-mode-auto".into(),
                menu_auto_label.into(),
            ),
            (
                WorkspaceMode::Classic,
                "header-workspace-mode-manual".into(),
                menu_manual_label.into(),
            ),
        ],
        mode,
        crate::panels::RadioMark::Check,
        move |app, mode| {
            backend.update(app, |backend, backend_cx| {
                backend.set_workspace_mode(&group, mode, backend_cx);
            });
            item_shell.update(app, |shell, cx| {
                shell.set_header_workspace_mode_open(false, cx);
            });
        },
    );

    let pill = workspace_pill("header-workspace-mode-pill", label, p, cx);

    div()
        .id("header-workspace-mode-tip")
        .tooltip(crate::panels::common::text_tooltip(tooltip))
        .child(
            MoonPopover::new("header-workspace-mode")
                .placement(MoonPopoverPlacement::BottomStart)
                .fit_content()
                .open(open)
                .on_open_change(move |open, _, cx| {
                    shell.update(cx, |shell, cx| {
                        shell.set_header_workspace_mode_open(open, cx);
                    });
                })
                .trigger(pill)
                .content(
                    MoonPopupMenu::new("header-workspace-mode-menu")
                        .fit_width(150.0, 560.0)
                        .size(MoonSize::Xs)
                        .mono(true)
                        .items(items)
                        .render(),
                ),
        )
        .into_any_element()
}

/// Render the header ticker as `1 BTC = 61 333$ 1h +0.1% 24h +2.0%`.
///
/// Price and signed deltas come from `MarketDataSource::market_ticker`. A click opens the market;
/// a double-click opens the source popup hosted by [`Shell`]. When `show_deltas` is false, only the
/// price remains.
///
/// Args:
///     group: Group whose current Auto authority owns the retained ticker callback.
///     sel: Resolved ticker core and market, or `None` for the fallback source picker.
///     show_deltas: Whether one-hour and one-day changes fit in the current chrome width.
///     backend: Shared market data and chart-request authority.
///     shell: Header owner used to toggle the ticker source popup.
///     p: Active Moon palette.
///     cx: Application context used to read data and render scaled metrics.
///
/// Returns:
///     A ticker element whose delayed chart navigation cannot bypass the Auto rail.
fn ticker_readout(
    group: String,
    sel: Option<(moon_core::session::CoreId, String)>,
    show_deltas: bool,
    backend: &Entity<Backend>,
    shell: Entity<Shell>,
    p: MoonPalette,
    cx: &App,
) -> impl IntoElement {
    let data = sel.as_ref().and_then(|(core, market)| {
        let b = backend.read(cx);
        let t = b.session.market_source().market_ticker(*core, market)?;
        Some((market.clone(), t))
    });
    let base = sel
        .as_ref()
        .map(|(core, market)| {
            backend
                .read(cx)
                .session
                .market_source()
                .market_label(*core, market)
                .coin
        })
        .unwrap_or_else(|| "BTC".to_string());
    // Each delta carries its window as a label; without one the tooltip is the only place that
    // says which span a percentage covers. Colour goes through `design::delta_tone`, the ONE
    // sign-to-colour mapping, so this readout can never drift from every other money cell.
    let delta_span = |label: String, v: f64| {
        let (text, color) = match fmt::signed_pct(v, 1) {
            // Zero renders neutral: colouring it would report movement that is not there.
            Some((text, sign)) => (text, design::delta_tone(sign).color(p)),
            None => ("—".to_string(), p.text_muted),
        };
        h_flex()
            .gap(design::ui_px(cx, 3.0))
            .items_center()
            .child(
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .child(label),
            )
            .child(div().text_color(rgb(color)).child(text))
            .into_any_element()
    };
    let mut row = h_flex()
        .id("header-ticker")
        .flex_none()
        .items_center()
        // Wider than the U+0020 inside a grouped price ("61 333"): with a narrower gap the eye
        // binds "333$" to the next token and reads the thousands group as a separate number.
        .gap(design::ui_px(cx, 10.0))
        .font_family(design::mono())
        .text_size(design::t_body(cx))
        .cursor_pointer()
        .child(
            div()
                .text_color(rgb(p.text_soft))
                .child(format!("1 {base} =")),
        );
    match data {
        Some((_, t)) => {
            row = row
                .child(
                    div()
                        .text_color(rgb(p.text))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(fmt_ticker_price(t.last)),
                )
                .children(
                    show_deltas
                        .then(|| delta_span(t!("header.delta_1h").to_string(), t.delta_1h_pct)),
                )
                .children(
                    show_deltas
                        .then(|| delta_span(t!("header.delta_24h").to_string(), t.delta_24h_pct)),
                );
        }
        None => {
            row = row.child(div().text_color(rgb(p.text_muted)).child("—"));
        }
    }
    let backend = backend.clone();
    row.tooltip(|_w, cx| {
        cx.new(|_| moon_ui::MoonTooltipView::new(t!("header.ticker_tip").to_string()))
            .into()
    })
    // A single click opens the ticker coin's chart on Main, matching ticker clicks in Orders and
    // Assets; a double-click opens the coin/core picker. The first click of a double-click may
    // already queue a chart request, but it does not raise the window because `activate` is false.
    .on_click(move |ev: &ClickEvent, window, cx| {
        if ev.click_count() >= 2 {
            shell.update(cx, |s, cx| s.toggle_ticker_popup(window, cx));
            return;
        }
        let Some((core, market)) = sel.clone() else {
            // An unresolved source has no core or market to open, so show the picker instead.
            shell.update(cx, |s, cx| s.toggle_ticker_popup(window, cx));
            return;
        };
        backend.update(cx, |b, bcx| {
            if b.open_on_main_if_authorized(Some(&group), (core, market), false) {
                bcx.notify();
            }
        });
    })
}

/// Format a ticker price with a trailing dollar sign and magnitude-based precision.
///
/// Values at least 1000 are rounded to an integer and grouped with spaces, values at least 1 use
/// two decimal places, and lower values use four decimal places.
///
/// # Arguments
///
/// * `v` - Price value to format.
///
/// # Returns
///
/// The formatted price string.
fn fmt_ticker_price(v: f64) -> String {
    if v >= 1000.0 {
        let mut s = fmt::group_thousands(&format!("{v:.0}"));
        s.push('$');
        s
    } else if v >= 1.0 {
        format!("{v:.2}$")
    } else {
        format!("{v:.4}$")
    }
}

/// Fit a header core label and return the selector pill's content-driven width.
///
/// Args:
///     text: Full active-core label.
///     max_label_w: Maximum rendered width available to the label.
///     chrome_w: Rendered pill width outside the label.
///     measure: Function returning rendered width for arbitrary label fragments.
///
/// Returns:
///     The fitted label and its measured width plus pill chrome, rounded to a whole pixel.
pub(super) fn fit_header_core_trigger(
    text: &str,
    max_label_w: f32,
    chrome_w: f32,
    measure: impl Fn(&str) -> f32,
) -> (String, f32) {
    let (label, label_w) = design::fit_text(text, max_label_w, measure);
    (label, (label_w + chrome_w).ceil())
}

/// Share space between the two unbounded names. At the group minimum, reserve the
/// brand, mode, trading status, dividers and frame controls before fitting either label.
pub(super) fn header_label_cap(width: f32, max: f32, cx: &App) -> f32 {
    let extra = (width - crate::window::group_window::GROUP_WINDOW_MIN_W).max(0.);
    (design::ui_value(cx, 36.) + extra * 0.22).min(design::font_w(cx, max))
}

/// Build the active-core control for Classic or the passive Auto workspace scope indicator.
///
/// Classic choices come from the group's cores. [`Backend::active_trade_core`] prefers a still-valid
/// remembered Classic selection, the current trading target, and finally the group's first core.
/// Auto instead reads only the rail-owned workspace selection, displays Overview when it is empty,
/// and returns a disabled caret-free pill without building a popover.
/// The trading target can come from Main's active fullscreen chart or a locked comparison anchor
/// in an Add or Custom tab. Command controls use the same active core; per-core display figures
/// suppress themselves first when Auto Overview names no single core.
///
/// # Arguments
///
/// * `group` - Group whose trading cores should be listed.
/// * `backend` - Backend that owns core state and the remembered group selection.
/// * `shell` - Shell that owns the selector's controlled open state.
/// * `open` - Whether the selector popover is currently open.
/// * `p` - Active palette used to render status and text colors.
/// * `cx` - Application context used to read state and measure labels.
///
/// # Returns
///
/// The interactive Classic selector, passive Auto indicator, or a Classic placeholder when the
/// group has no cores.
fn core_selector(
    group: &str,
    backend: &Entity<Backend>,
    shell: Entity<Shell>,
    open: bool,
    chrome_width: f32,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    // The pill follows the control-tier ordinary-control height so it shares one top/bottom edge
    // with the neighbouring buttons; its content width is still capped below so a long
    // user-defined name cannot displace the header's right-hand readouts.
    let b = backend.read(cx);
    // Filtered here rather than at `Backend::group_cores`, whose other callers include the
    // membership-authority functions themselves: dropping non-members here also keeps
    // `raw_active_name` below from naming a hidden core, since it looks the active id up in this
    // same filtered list.
    let cores: Vec<(moon_core::session::CoreId, String)> = b
        .group_cores(group)
        .into_iter()
        .filter(|(id, _)| b.core_displayed_in_group(group, *id))
        .collect();
    let auto = b.workspace_mode(group) == WorkspaceMode::AutoTrading;
    let active = if auto {
        b.valid_auto_workspace_core(group)
    } else {
        b.active_trade_core(group)
    };
    let store = b.session.store();

    // Render a static placeholder instead of an empty drop-down when the group has no cores.
    if cores.is_empty() && !auto {
        return MoonTag::new()
            .outline()
            .rounded_full()
            .child(design::status_dot(p.text_muted, cx))
            .label(
                design::fit_text(
                    &t!("header.no_cores"),
                    header_label_cap(chrome_width, design::HEADER_LABEL_MAX_W, cx),
                    |text| design::ui_text_width_zoomed(cx, text, design::BODY_TEXT, 500., false),
                )
                .0,
            )
            .into_any_element();
    }

    let active_ready = active
        .and_then(|id| store.core(id))
        .map(|c| c.status == ConnStatus::Ready)
        .unwrap_or(false);
    let dot_color = if auto && active.is_none() {
        p.accent
    } else if active_ready {
        design::positive_color(p)
    } else {
        design::danger_color(p)
    };
    // Normal labels size the pill to their measured content, avoiding an empty tail. The text cap
    // still prevents an anomalously long configured name from displacing the rest of the header.
    let raw_active_name = active
        .and_then(|id| cores.iter().find(|(cid, _)| *cid == id))
        .map(|(_, n)| n.clone())
        .unwrap_or_else(|| {
            if auto {
                t!("workspace.overview").to_string()
            } else {
                "—".to_string()
            }
        });
    // Chrome outside the label: left/right padding, status dot, gap, and borders. The absolute
    // caret occupies the right-padding reservation instead of adding another flex child.
    let (active_name, trigger_w) = fit_header_core_trigger(
        &raw_active_name,
        header_label_cap(chrome_width, design::HEADER_LABEL_MAX_W, cx),
        design::ui_value(cx, 44.0),
        |text| design::ui_text_width_zoomed(cx, text, design::BODY_TEXT, 500.0, true),
    );
    let trigger_h = design::action_control_h_value(cx);
    // `MoonSelectorPill` takes `height` and `radius` in DESIGN units and scales them by
    // `tokens.ui()` itself, while `bounds` takes final pixels. `trigger_h` is already scaled, so
    // undo that once here and feed the design-unit value to the two that will be scaled again —
    // otherwise the radius is scaled twice and the pill stops being a stadium at any `ui_scale`
    // other than the default 1.0, where the double multiply is invisible.
    let trigger_h_units = trigger_h / design::ui_value(cx, 1.0);

    // The header renders continuously, but exchange discovery scans every client snapshot. Build
    // the hidden menu only after controlled open state triggers a repaint.
    let items = if open && !auto {
        let venues = b.session.core_venues();
        let sections = crate::controls::core_menu_sections(&cores, venues);
        let mut items = Vec::with_capacity(cores.len() + sections.len());
        for (venue, members) in sections {
            let exchange_label = crate::controls::venue_section_label(venue);
            items.push(MoonMenuItem::label(exchange_label));
            for (id, name) in members {
                let backend = backend.clone();
                let group = group.to_string();
                let item_shell = shell.clone();
                items.push(
                    MoonMenuItem::with_key(format!("core-{id}"), name)
                        .selected(active == Some(id))
                        .checked(active == Some(id))
                        .on_click(move |_, _, cx| {
                            backend.update(cx, |b, bcx| {
                                if b.workspace_mode(&group) == WorkspaceMode::AutoTrading {
                                    return;
                                }
                                b.set_active_trade_core(&group, id);
                                bcx.notify();
                            });
                            item_shell.update(cx, |shell, cx| {
                                shell.set_header_core_selector_open(false, cx);
                            });
                        }),
                );
            }
        }
        items
    } else {
        Vec::new()
    };

    // Use the canonical `MoonSelectorPill` visual, with a glowing status dot and caret icon, as
    // the `MoonPopover` trigger. The explicit bounds below give its absolute root a measurable,
    // content-driven anchor; the content remains a `MoonPopupMenu` listing the cores. Shell
    // controls open state so selecting a core closes the popover while exchange labels and scroll
    // interactions do not.
    //
    // The pill uses `p.panel` as its background and `p.border` as an explicit border, keeping the
    // shape legible against the `shell_high` header unlike the old borderless Panel variant.
    //
    let pill = div()
        .relative()
        .flex_none()
        .w(px(trigger_w))
        .h(px(trigger_h))
        .child(
            MoonSelectorPill::new("header-core-pill")
                .bounds(MoonRect::new(0.0, 0.0, trigger_w, trigger_h))
                .height(trigger_h_units)
                .radius(trigger_h_units / 2.0)
                .leading_dot(dot_color)
                .disabled(auto)
                .caret(!auto)
                .segment(
                    MoonSelectorSegment::new(active_name)
                        .color(p.text)
                        .weight(500.0)
                        .font_size(design::body_font_base(cx, 0.0)),
                )
                .render(),
        );
    if auto {
        return pill.into_any_element();
    }

    MoonPopover::new("header-core-selector")
        .placement(MoonPopoverPlacement::BottomStart)
        .fit_content()
        .open(open)
        .on_open_change(move |open, _, cx| {
            shell.update(cx, |shell, cx| {
                shell.set_header_core_selector_open(open, cx);
            });
        })
        .trigger(
            // MoonSelectorPill::bounds is absolute. This explicit in-flow box therefore owns the
            // exact geometry MoonPopover measures and keeps BottomStart anchored to its left edge.
            pill,
        )
        .content(
            MoonPopupMenu::new("header-core-menu")
                .fit_width(180.0, 560.0)
                .size(MoonSize::Xs)
                .max_height_ui(520.0)
                .items(items)
                .render(),
        )
        .into_any_element()
}

/// Render one header gear button and its anchored settings `MoonPopover`.
///
/// Shared by the core-settings gear and the quiet-mode gear: one place that pairs a header trigger
/// with a content-width popover and its controlled open state. Shell owns that state through
/// `on_open_change`, while the popover handles outside-click dismissal.
///
/// Returns the `MoonPopover` itself rather than an opaque element so a caller whose content carries
/// `MoonDropdown`s can switch that dismissal off — their menus paint in their own deferred layers
/// and would read as an outside click. See the core-settings gear below.
///
/// Args:
///     id: Stable element identity; the popover derives its own id from it.
///     placement: Which corner of the trigger the popup hangs from.
///     content_width: Font-scaled content width the popup declares.
///     open: Whether the popup is up.
///     content: Lazily built content, present only while `open`.
///     trigger: The button that opens it — the header core gear keeps its own Action-sized button,
///         while the quiet-mode gear reuses the panels' shared `popup_gear_trigger`.
///     on_open_change: Handler that records the requested open state on Shell.
///
/// Returns:
///     The given trigger with its popover attached.
#[allow(clippy::too_many_arguments)]
pub(crate) fn header_gear_popover(
    id: &'static str,
    placement: MoonPopoverPlacement,
    content_width: f32,
    open: bool,
    content: Option<AnyElement>,
    trigger: impl IntoElement,
    on_open_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> MoonPopover {
    MoonPopover::new(SharedString::from(format!("{id}-popover")))
        .placement(placement)
        .content_width_font(content_width)
        .open(open)
        .on_open_change(on_open_change)
        .trigger(trigger)
        .content(content.unwrap_or_else(|| div().into_any_element()))
}

/// Header balance.
///
/// The caller supplies `Some` only for states with a usable value. `None` therefore represents
/// no core, no snapshot, or no valid valuation and renders as a dash. A `Stale` figure is shown
/// muted and tagged so a retained pre-outage number is not presented as current. Usable figures
/// render in `free / total USDT` order with the shared grouped amount format.
///
/// `show_total` is false on a window too narrow for the " / total USDT" tail
/// (`design::header_balance_total_visible`). The row then keeps the free amount alone and the
/// tooltip leads with the full line, so the total is hidden from the row but never lost.
///
/// Double-click reveals Assets: Auto requests the existing group-owned surface, Classic opens the
/// singleton window. A dash is still clickable so a first-time user with no snapshot yet can reach
/// the same panel.
fn balance_label(
    group: String,
    backend: Entity<Backend>,
    balance: Option<(BalanceState, f64, f64)>,
    show_total: bool,
    p: MoonPalette,
    cx: &App,
) -> impl IntoElement {
    // The shared amount format, precision included: the Assets panel renders these same figures,
    // and a locally formatted string drifts from it on trailing zeros. Spaces on BOTH sides of the
    // slash: " /19983" reads as a fraction of the free amount.
    let amounts = balance.map(|(state, free, total)| {
        (
            state.is_current(),
            fmt::usd_grouped(free),
            format!(" / {} USDT", fmt::usd_grouped(total)),
        )
    });
    // With the tail off the row the tooltip leads with the whole figure, stale tag included: it
    // hovers over the "Balance:" label already, so the figures need no label of their own.
    let tip = t!("header.balance_tip").to_string();
    let tooltip = match &amounts {
        Some((live, free_text, total_text)) if !show_total => {
            let stale = if *live {
                String::new()
            } else {
                format!(" {}", t!("assets.balance_stale"))
            };
            format!("{free_text}{total_text}{stale}\n{tip}")
        }
        _ => tip,
    };
    let row = h_flex()
        .id("header-balance")
        .flex_none()
        .gap(px(0.0))
        .font_family(design::mono())
        .text_size(design::t_body(cx))
        .text_color(rgb(p.text_soft))
        .cursor_pointer()
        .tooltip(crate::panels::common::text_tooltip(tooltip))
        .on_click(move |ev: &ClickEvent, window, cx| {
            if ev.click_count() < 2 {
                return;
            }
            let auto = backend.update(cx, |b, bcx| {
                if b.request_assets_surface(&group) {
                    bcx.notify();
                    true
                } else {
                    false
                }
            });
            if !auto {
                let owner_display = crate::window::windowing::window_display_id(window, cx);
                crate::panels::open_assets_window(
                    backend.clone(),
                    Some(window.window_handle()),
                    owner_display,
                    cx,
                );
            }
        })
        .child("Balance: ");
    let Some((live, free_text, total_text)) = amounts else {
        return row.child(div().text_color(rgb(p.text_muted)).child("—"));
    };
    row.child(
        div()
            .text_color(rgb(if live { p.text } else { p.text_muted }))
            .font_weight(FontWeight::SEMIBOLD)
            .child(free_text),
    )
    .when(show_total, |el| {
        el.child(div().text_color(rgb(p.text_muted)).child(total_text))
    })
    .when(!live, |el| {
        el.child(
            div()
                .text_color(rgb(p.text_muted))
                .child(format!(" {}", t!("assets.balance_stale"))),
        )
    })
}

#[cfg(test)]
mod tests;
