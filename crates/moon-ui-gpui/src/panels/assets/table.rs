//! Assets window chrome: the control bar (core selector, dust threshold, field selector), the
//! positions/balances table, the footer, and the "Wallets" section core list (free/total).
//!
//! The footer carries both summaries the panel produces — the visible rows on the left, the
//! scope's account equity on the right — with [`super::balances`] rendering the account side.
//! `AssetsView` supplies table rows already ordered — by the active header sort, otherwise by
//! descending raw USDT value — and the visible field set; both live in [`super::columns`]. The
//! table renders that order and uses caller-owned column-width state, restored and persisted
//! separately for dock and window contexts by the panel owner.

use super::*;
use crate::controls::{CoinMenuCtx, CoinMenuOrigin};
use crate::problem_report::covers::{Alias, Kind, covered_name, covered_sum, private_cell};
use gpui::prelude::FluentBuilder;
use moon_core::util::fmt;
use moon_ui::{
    MoonButtonVariant, MoonDisclosure, MoonNotification, MoonSize, MoonText, MoonWindowExt as _,
};
use rust_i18n::t;

/// Open the shared coin context menu from an Assets row's ticker right-click.
///
/// Balance rows carry no strategy or order data, so the menu contains navigation and core
/// blacklist actions. Its selected-core set comes from `query_cores()`: retained Classic scope,
/// effective Auto scope for a group panel, or the global window's local selection.
///
/// Args:
///     core: Core that owns the clicked balance row.
///     market: Resolved market used by navigation entries.
///     coin: Core-native token spelling used by blacklist entries.
///     view: Owning group or global Assets view.
///     pos: Window-coordinate popup position.
///     window: Window that owns the context menu.
///     app: Application context used to resolve current scope and open the menu.
///
/// Returns:
///     Nothing; an applicable menu is opened at `pos`.
fn open_asset_coin_menu(
    core: CoreId,
    market: String,
    coin: String,
    view: &Entity<AssetsView>,
    pos: Point<Pixels>,
    window: &mut Window,
    app: &mut App,
) {
    app.stop_propagation();
    let (backend, workspace_group) = {
        let panel = view.read(app);
        let workspace_group = match &panel.scope {
            AssetsScope::Group(group) => Some(group.clone()),
            AssetsScope::All => None,
        };
        (panel.backend.clone(), workspace_group)
    };
    let (selected_cores, core_name) = {
        let b = backend.read(app);
        let sessions = b.session.sessions();
        let selected: Vec<CoreId> = view
            .read(app)
            .query_cores(b)
            .into_iter()
            .map(|(core, _)| core)
            .collect();
        let name = sessions
            .iter()
            .find(|s| s.id == core)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        (selected, name)
    };
    let ctx = CoinMenuCtx {
        core,
        core_name,
        market,
        coin,
        selected_cores,
        strat_id: None,
        strat_name: None,
        order: None,
        workspace_group,
        side: None,
        short: false,
        origin: CoinMenuOrigin::OrderTable,
        history: None,
        report: None,
        screener_copy: Vec::new(),
    };
    crate::controls::open_coin_menu(ctx, backend, pos, window, app);
}

/// Pointer x and roster BASE width captured at the instant a roster-column divider drag began.
///
/// Held on [`AssetsView`] for the life of one drag. `base_w` is the BASE width, not the painted
/// one — see [`super::roster_width::dragged`]. The anchor is captured once because the grabbed
/// edge is the column's own right edge, so relayout of that edge cannot compound the delta.
#[derive(Clone, Copy, Debug)]
pub(super) struct RosterDragAnchor {
    /// Pointer x at the grab, in window pixels.
    pub(super) mouse_x: f32,
    /// The roster's base width at the grab.
    pub(super) base_w: f32,
}

/// The preferred width is saved in drag units. The live floor only protects the
/// figures and a short identifying tail, without rewriting the user's preference.
#[derive(Clone, Copy)]
pub(super) struct RosterWidths {
    auto_base: f32,
    minimum: Pixels,
}

impl RosterWidths {
    /// Apply the live floor to both the drag origin and the stored result of an actual drag.
    fn visible_base(self, requested: f32, scale: f32) -> f32 {
        requested
            .max(f32::from(self.minimum) / scale)
            .min(roster_width::MAX_BASE_W)
    }
}

/// Presentation inputs the roster's measured width depends on, beside the aggregates themselves.
///
/// Mirrors `panels::report::widths`'s `NaturalWidthsEnvironment`, which exists for exactly this
/// reason: a content-measured width is valid only for the typography and the LANGUAGE it was
/// measured in, and neither of those bumps a DATA revision — `assets_sig` hashes the cores, their
/// data revisions and the account, label and venue inputs, never the language or typography. Settings applies a language or scale change LIVE to
/// open windows, so keying the width on `cached_aggs` alone would leave the column sized for the
/// previous locale until some balance happened to move, which on a quiet account is never.
///
/// The localized part is real rather than theoretical: `balances::figure_width` measures the
/// trust markers `assets.balance_stale` / `assets.balance_unpriced`, whose length differs per
/// language.
#[derive(Clone, PartialEq)]
pub(super) struct RosterWidthEnv {
    /// Rendered body text size, which moves with the theme base and the legacy font-delta channel.
    /// Covers the caption size too — it is derived from the same base.
    body_bits: u32,
    /// UI geometry scale, which moves the row's padding and the figure's internal gap.
    ui_bits: u32,
    /// Font-width scale: the divisor that turns a rendered measurement back into base units.
    scale_bits: u32,
    /// Active locale, because the measured trust markers are localized.
    locale: String,
}

/// GPUI drag payload identifying the panel whose roster divider is being dragged. Carries no
/// visual.
///
/// `view` guards the payload: a docked tab and the global window each register a listener for
/// this payload type, so without the check a drag started in one would resize the roster of
/// the other.
#[derive(Clone, Debug)]
struct RosterResizeDrag {
    /// Entity id of the panel that owns the handle being dragged.
    view: EntityId,
}

impl Render for RosterResizeDrag {
    /// Render nothing: the payload exists only for GPUI's drag routing, and the column itself is
    /// the drag feedback.
    ///
    /// Args:
    ///     _: Window supplied by GPUI; unused because the payload has no visual.
    ///     _: Entity context supplied by GPUI; unused because the payload has no visual state.
    ///
    /// Returns:
    ///     An empty element.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl AssetsView {
    /// The selector and dust threshold keep their slots in a preview. Every summary figure — the row
    /// count, Σ over visible rows, and the scope balance — is rendered by [`Self::footer`].
    pub(super) fn core_bar(&self, cores: &OrderedCores, cx: &Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        h_flex()
            .w_full()
            .flex_none()
            .gap_2()
            .items_center()
            .px_2()
            .py_1()
            .child(crate::shell::editor::corner_control(
                self.core_combo(cores, cx),
                cx,
            ))
            // Pair the dust-threshold slider with its `≥ N$` label; zero shows everything. The
            // mouse wheel changes the threshold by $1 because dragging the narrow slider is hard.
            .child(
                div()
                    .id("assets-min-value-wheel")
                    .w(design::ui_px(cx, 120.0))
                    // Explain that zero shows everything and the mouse wheel adjusts the value.
                    .tooltip(move |window, cx| {
                        let tip = t!("assets.min_value_hint").to_string();
                        crate::panels::common::text_tooltip(tip)(window, cx)
                    })
                    .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, window, cx| {
                        let dy = match ev.delta {
                            ScrollDelta::Lines(pt) => pt.y,
                            ScrollDelta::Pixels(pt) => f32::from(pt.y),
                        };
                        if dy == 0.0 {
                            return;
                        }
                        let next = (this.min_value_usd + if dy > 0.0 { 1.0 } else { -1.0 })
                            .clamp(0.0, 100.0);
                        if next != this.min_value_usd {
                            this.min_value_usd = next;
                            this.min_value_slider.update(cx, |s, c| {
                                s.set_value(next as f32, window, c);
                            });
                            let backend = this.backend.clone();
                            this.rebuild_cache(backend.read(cx));
                            this.persist_min_value(cx);
                            cx.notify();
                        }
                    }))
                    .child(crate::shell::editor::corner_control(
                        MoonSlider::new(&self.min_value_slider)
                            .id("assets-min-value")
                            .height(18.0),
                        cx,
                    )),
            )
            .child(
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .child(covered_sum(format!("≥ {}$", fmt::usd(self.min_value_usd)))),
            )
            // The field selector sits at the RIGHT edge, apart from the filters — the same split
            // Orders, Report and the Screener use.
            .child(div().flex_1())
            .child(crate::shell::editor::corner_control(
                self.columns_menu(cx),
                cx,
            ))
    }

    /// Render the shared exchange-grouped core selector under the current scope authority.
    ///
    /// Global and Classic group views expose the retained multi-selection. Group Auto renders a
    /// non-interactive pinned scope chip naming the effective workspace label instead of the
    /// selector, leaving Classic state unchanged. Classic counts the available members of
    /// the retained pick, even when none remain.
    ///
    /// Args:
    ///     cores: Scoped cores in canonical display order.
    ///     cx: View context used to read exchanges and wire selection callbacks.
    ///
    /// Returns:
    ///     Interactive retained-scope selector or non-interactive pinned scope chip.
    pub(super) fn core_combo(&self, cores: &OrderedCores, cx: &Context<Self>) -> impl IntoElement {
        let b = self.backend.read(cx);
        let scope = self
            .effective_scope(b)
            .map(|scope| self.block.header_scope(b, scope));
        let workspace_owned = scope
            .as_ref()
            .is_some_and(EffectiveCoreScope::is_workspace_owned);
        let effective_selection: HashSet<CoreId> = scope
            .as_ref()
            .map(|scope| scope.ids().iter().copied().collect())
            .unwrap_or_default();
        let pinned_label = scope.as_ref().and_then(|scope| match scope.label() {
            crate::workspace::EffectiveScopeLabel::Overview => Some(self.block.overview_label(
                b,
                scope.ids(),
                |n| t!("assets.cores_n", n = n).to_string(),
            )),
            crate::workspace::EffectiveScopeLabel::Core(core) => cores
                .iter()
                .find(|(id, _)| *id == core)
                .map(|(_, name)| name.clone()),
            crate::workspace::EffectiveScopeLabel::All
            | crate::workspace::EffectiveScopeLabel::Selection(_) => None,
        });
        let selection = if workspace_owned {
            &effective_selection
        } else {
            &self.sel_cores
        };
        if workspace_owned {
            let p = MoonPalette::active(cx);
            let label = pinned_label.unwrap_or_else(|| {
                crate::controls::core_selection_summary(
                    cores,
                    selection,
                    crate::controls::CoreAllRowMode::ImplicitOrComplete,
                    t!("assets.all_cores").as_ref(),
                    &|n| t!("assets.cores_n", n = n).to_string(),
                )
                .label
            });
            let width = px(crate::controls::pinned_scope_width(
                cx,
                &label,
                crate::controls::CORE_COMBO_TRIGGER_W,
                crate::controls::PINNED_SCOPE_TRIGGER_MAX_W,
            ));
            #[cfg(test)]
            crate::panels::common::tests::record_scope_label(&label);
            let chip = crate::panels::pinned_scope_host(
                "assets-core-tip",
                "assets-core",
                label,
                width,
                p,
                cx,
            );
            crate::problem_report::covers::pinned_core(
                scope
                    .as_ref()
                    .map_or(crate::workspace::EffectiveScopeLabel::All, |scope| {
                        scope.label()
                    }),
                chip,
            )
        } else {
            let view = cx.entity();
            let exchange_view = view.clone();
            let venues = self.backend.read(cx).session.core_venues();
            let extras =
                crate::controls::core_combo_extras(!workspace_owned, &view, &self.backend, cx);
            crate::controls::core_combo(
                "assets-core",
                cores,
                venues,
                selection,
                crate::controls::CoreAllRowMode::ImplicitOrComplete,
                t!("assets.all_cores").to_string(),
                |n| {
                    let label = t!("assets.cores_n", n = n).to_string();
                    #[cfg(test)]
                    crate::panels::common::tests::record_scope_label(&label);
                    label
                },
                170.0,
                extras,
                cx,
                move |id, app| {
                    view.update(app, |t, c| t.toggle_core(id, c));
                },
                move |exchange_cores, app| {
                    exchange_view.update(app, |t, c| {
                        t.toggle_exchange_cores(exchange_cores, c);
                    });
                },
            )
            .into_any_element()
        }
    }

    /// The panel footer: one row carrying two semantically distinct summaries.
    ///
    /// LEFT — the rows currently in the TABLE: how many, and Σ of their value after the dust
    /// filter. RIGHT — the ACCOUNTS: equity across every in-scope core
    /// ([`super::balances::summary_group`]).
    ///
    /// The two share a line but are not the same quantity: a futures core with no open positions
    /// can have an empty table (Σ = 0) and a fully funded account. Three devices keep them apart:
    /// the divider between the groups, different nouns ("positions" versus "cores"), and a tooltip on
    /// each group naming what it sums. It is also why Σ sits beside its own count rather than at
    /// the far right:
    /// tight inner gaps bind a value to its label, the wide outer gap and the spacer separate
    /// the subjects.
    ///
    /// Σ obeys the same honesty rules as the balance side: it is muted once any visible row was
    /// dropped from it for a non-finite value (the row count still includes that row), and a dash
    /// when rows exist but none contributes. An actually empty table retains its known Σ of zero.
    /// The tooltip names any excluded-row count.
    ///
    /// Narrow docks clip, never scroll — a scrolling footer hides information behind an
    /// affordance nobody looks for. The left group and the divider are `flex_none`; the balance
    /// group yields first and owns its own clipping/tooltip contract (see
    /// [`super::balances::summary_group`]).
    pub(super) fn footer(&self, cx: &Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let b = self.backend.read(cx);
        if let Some(scope) = self.effective_scope(b)
            && let Some(message) = self.block.missing(b, &scope)
        {
            return crate::panels::footer_row(cx).overflow_hidden().child(
                crate::panels::common::whole_rows::figure(
                    crate::panels::footer_caption(message, p, cx).flex_none(),
                ),
            );
        }
        let count = self.cached_entries.len();
        let excluded = self.cached_value_excluded;
        // Σ is muted the moment it stops covering every counted row, and becomes a dash when it
        // covers none of them — the same "partial is not complete" rule the balance group uses.
        //
        // It deliberately does NOT share the balance group's dash rule outright: an EMPTY table
        // is a known zero (no rows, so their sum really is nothing), while the balance group's
        // `counted == 0` means the cores have not reported and the figure is unknown. Same glyph,
        // different question — merging them would print a dash over an honest zero.
        let sigma = if excluded > 0 && excluded == count {
            super::balances::DASH.to_string()
        } else {
            super::balances::money_or_dash(self.cached_total_value)
        };
        let mut table_tip = t!("assets.footer_table_hint").to_string();
        if excluded > 0 {
            table_tip.push('\n');
            table_tip.push_str(&t!("assets.footer_rows_unpriced", n = excluded));
        }
        crate::panels::footer_row(cx)
            .overflow_x_hidden()
            .child(
                h_flex()
                    .id("assets-footer-table")
                    .flex_none()
                    .items_center()
                    .gap(design::ui_px(cx, 5.0))
                    .tooltip(crate::panels::common::text_tooltip(table_tip))
                    .child(crate::panels::footer_caption(
                        t!("assets.section_positions").to_string(),
                        p,
                        cx,
                    ))
                    .child(crate::panels::common::whole_rows::figure(
                        crate::panels::footer_value(format!("{count}"), p, cx).flex_none(),
                    ))
                    .child(crate::panels::common::whole_rows::figure(
                        super::balances::amount(
                            format!("Σ {sigma}"),
                            if excluded == 0 {
                                p.text_soft
                            } else {
                                p.text_muted
                            },
                            cx,
                        ),
                    )),
            )
            .child(div().flex_1())
            .child(design::vline(cx, 12.0, p.border))
            .child(crate::panels::common::whole_rows::figure(
                super::balances::summary_group(
                    &self.cached_aggs,
                    &HashSet::new(),
                    self.cached_scope_marker.as_ref(),
                    cx.entity().downgrade(),
                    cx,
                ),
            ))
    }

    /// The note above the footer naming the in-scope Compact cores, or `None` when there are none.
    ///
    /// A Compact core loads only the markets its checked strategies' whitelists name, so the table
    /// cannot show a position or balance it holds on any other coin — the core neither loads nor
    /// manages those markets. Without the note an incomplete account reads as a complete one.
    /// One line that clips on a narrow dock; the tooltip carries the full explanation.
    pub(super) fn compact_note(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.cached_compact_cores.is_empty() {
            return None;
        }
        let p = MoonPalette::active(cx);
        let cores = self.cached_compact_cores.join(", ");
        Some(
            crate::panels::footer_row(cx)
                .id("assets-compact-note")
                .overflow_x_hidden()
                .tooltip(move |window, cx| {
                    crate::panels::common::tooltip_face(
                        t!("assets.compact_note_tip").to_string(),
                        false,
                        Some(440.0),
                    )(window, cx)
                })
                .child(crate::problem_report::covers::covered_whole(
                    crate::panels::footer_caption(
                        t!("assets.compact_note", cores = cores).to_string(),
                        p,
                        cx,
                    )
                    .min_w(px(0.0))
                    .truncate(),
                ))
                .into_any_element(),
        )
    }

    /// The footer balance group's tooltip for the panel as it is now.
    ///
    /// The one place that says what the tooltip covers — every in-scope core, the scope marker,
    /// and the idle money of the accounts the total counts. Read only by the tooltip itself, as
    /// it opens and on every repaint while it is open ([`super::balances::summary_group`]); the
    /// footer row does not build it.
    ///
    /// The age of the idle sum is worded here rather than cached: it is read in the header's
    /// clock zone and against today's date, and both move without the panel's data moving.
    pub(super) fn footer_tip(&self, cx: &App) -> super::balances::SummaryTip {
        let footer = self.cached_idle_footer;
        let idle = super::balances::IdleNote {
            total: footer.total,
            as_of: footer
                .as_of_ms
                .and_then(|at_ms| as_of_text(at_ms, self.backend.read(cx))),
            waiting_for: footer.waiting_for,
        };
        super::balances::summary_tip_of(
            &self.cached_aggs,
            &HashSet::new(),
            self.cached_scope_marker.as_ref(),
            &idle,
        )
    }

    /// Design-space horizontal padding on each side of a roster row. SHARED by the row that draws
    /// it and by [`AssetsView::ensure_roster_auto_w`], which applies the same UI scaling while
    /// sizing the column around it — the two numbers must not drift apart.
    const ROSTER_ROW_PAD: f32 = 8.0;

    /// Design-space gap between a roster row's name cell and its figure, shared by
    /// [`AssetsView::wallet_core_row`] and the width arithmetic after the same UI scaling.
    const ROSTER_ROW_GAP: f32 = 16.0;

    /// Design-space gap between a core name and its idle-money mark, shared by
    /// [`AssetsView::wallet_core_row`] and the width arithmetic.
    const ROSTER_MARK_GAP: f32 = 8.0;

    /// Build one selectable core row of the wallet section's left list.
    ///
    /// Shared by both shapes of that list — grouped under exchange headings and flat — so the two
    /// cannot drift apart on what a click does: picking a transfer host asks that core for its
    /// transfer assets and rebuilds the cached snapshot, whichever shape the row was drawn in.
    ///
    /// Args:
    ///     agg: Balance aggregate of the core this row stands for.
    ///     selected: Core currently hosting the wallet containers, when one is in scope.
    ///     p: Active MoonUI palette, resolved once by the caller.
    ///     cx: Assets view context used to wire the click handler.
    ///
    /// Returns:
    ///     The row, styled as the active one when it is the current transfer host.
    fn wallet_core_row(
        &self,
        agg: &CoreAgg,
        selected: Option<CoreId>,
        p: MoonPalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let cid = agg.id;
        let active = selected == Some(cid);
        let marker = self.idle_marker(cid, p, cx);
        let mut item = Self::roster_line(agg, agg.name.clone(), marker, p, cx).on_click(
            cx.listener(move |this, _, window, cx| {
                if let AssetsScope::Group(_) = &this.scope
                    && let Some(scope) = this.effective_scope(this.backend.read(cx))
                {
                    if scope.is_auto_core() {
                        // A selected Auto core pins the wallet host to the rail.
                        return;
                    }
                    if scope.is_workspace_owned() {
                        // Auto Overview: pick a transfer host without touching the rail or
                        // Classic's retained `selected_core`.
                        if this.overview_wallet_pick != Some(cid) {
                            this.overview_wallet_pick = Some(cid);
                            if let Err(error) =
                                this.backend.read(cx).session.refresh_transfer_assets(cid)
                            {
                                log::warn!(
                                    "assets refresh failed for {}: {error}",
                                    moon_core::feed::core_label(cid)
                                );
                                window.push_notification(
                                    MoonNotification::error(error.to_string()),
                                    cx,
                                );
                            }
                            let backend = this.backend.clone();
                            this.rebuild_cache(backend.read(cx));
                            cx.notify();
                        }
                        return;
                    }
                }
                if this.selected_core != Some(cid) {
                    this.selected_core = Some(cid);
                    if let Err(error) = this.backend.read(cx).session.refresh_transfer_assets(cid) {
                        log::warn!(
                            "assets refresh failed for {}: {error}",
                            moon_core::feed::core_label(cid)
                        );
                        window.push_notification(MoonNotification::error(error.to_string()), cx);
                    }
                    let backend = this.backend.clone();
                    this.rebuild_cache(backend.read(cx));
                    cx.notify();
                }
            }),
        );
        if active {
            item = item.bg(rgb(p.panel)).text_color(rgb(p.blue));
        } else {
            item = item.hover(|s| s.bg(rgb(p.shell_high)));
        }
        item.into_any_element()
    }

    /// Text of a core's idle-money mark — each unused wallet by its name on the core's exchange
    /// and its value, e.g. `Funding 120.00$` — or `None` when the core carries no mark.
    ///
    /// Shared by the row and the roster's width measurement, so the column is sized to the very
    /// string the row draws.
    fn idle_text(&self, cid: CoreId, cx: &App) -> Option<String> {
        let mark = self.cached_idle.marks.get(&cid)?;
        let brand = super::core_brand(self.backend.read(cx), cid);
        Some(idle_mark_text(mark, brand))
    }

    /// The idle-money mark of a core row: quiet amber text right after the name.
    ///
    /// Its hover lists the coins in each wallet, the age of the figures and the scope of the
    /// assessment.
    fn idle_marker(&self, cid: CoreId, p: MoonPalette, cx: &Context<Self>) -> Option<AnyElement> {
        let mark = self.cached_idle.marks.get(&cid)?;
        let b = self.backend.read(cx);
        let brand = super::core_brand(b, cid);
        let mut lines: Vec<String> = mark
            .wallets
            .iter()
            .map(|wallet| {
                let coins: Vec<String> = wallet
                    .coins
                    .iter()
                    .map(|(coin, value)| format!("{coin} {}", money(*value)))
                    .collect();
                format!(
                    "{}: {}",
                    super::wallets::wallet_kind_label(wallet.kind, brand),
                    coins.join(" · ")
                )
            })
            .collect();
        if let Some(at) = as_of_text(mark.as_of_ms, b) {
            lines.push(t!("assets.wallet.idle_as_of", t = at).to_string());
        }
        let tip = lines.join("\n");
        Some(Self::idle_label(
            cid,
            idle_mark_text(mark, brand),
            tip,
            p,
            cx,
        ))
    }

    /// Keep the name, wallet mark and balance in one row for either grouping mode.
    fn roster_line(
        agg: &CoreAgg,
        name: impl IntoElement + 'static,
        marker: Option<AnyElement>,
        p: MoonPalette,
        cx: &App,
    ) -> Stateful<Div> {
        let cid = agg.id;
        let core_name = &agg.name;
        h_flex()
            .id(SharedString::from(format!("asset-core-{cid}")))
            .debug_selector(|| "asset-roster-line".into())
            .w_full()
            .h(design::fit_h_px(cx, 24.0, 13.0, 5.0))
            .px(design::ui_px(cx, Self::ROSTER_ROW_PAD))
            .items_center()
            .justify_between()
            .gap(design::ui_px(cx, Self::ROSTER_ROW_GAP))
            .cursor_pointer()
            .text_color(rgb(p.text))
            .whitespace_nowrap()
            // Both the wallet amount and the balance must remain readable after a drag.
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .gap(design::ui_px(cx, Self::ROSTER_MARK_GAP))
                    .child(
                        design::core_name()
                            .id(SharedString::from(format!("asset-core-name-{cid}")))
                            .debug_selector(|| "asset-roster-name".into())
                            // No `occlude`, unlike the resize handle: the click belongs to the
                            // row, and this cell only needs a hover target for the tooltip.
                            .tooltip(crate::panels::common::text_tooltip_value(core_name.clone()))
                            .child(covered_name(Alias::Core(cid), name)),
                    )
                    // Money the bots cannot trade with — in a wallet this core's account does not
                    // trade from — tagged right after the name: the one thing a user scans this
                    // list for before moving funds by hand. Absent otherwise.
                    .when_some(marker, |name, marker| name.child(marker)),
            )
            // Per-core trust, rendered by the module that owns the vocabulary — so a core
            // shown as current here cannot be one the footer total counts as stale.
            .child(
                div()
                    .flex_none()
                    .debug_selector(|| "asset-roster-figure".into())
                    .child(super::balances::figure(Some(agg), p, cx)),
            )
    }

    /// Paint the translated wallet amount with its coin breakdown on hover.
    fn idle_label(cid: CoreId, text: String, tip: String, p: MoonPalette, cx: &App) -> AnyElement {
        div()
            .id(SharedString::from(format!("asset-core-idle-{cid}")))
            .debug_selector(|| "asset-roster-idle".into())
            .flex_none()
            .whitespace_nowrap()
            .text_size(design::t_caption(cx))
            .text_color(rgb(p.amber))
            .tooltip(crate::panels::common::text_tooltip_with_detail(
                tip,
                t!("assets.wallet.idle_scope").to_string(),
            ))
            .child(covered_sum(text))
            .into_any_element()
    }

    /// Record where a roster-column divider drag began.
    ///
    /// Called once per drag, from the handle's `on_drag` constructor, which GPUI runs a single
    /// time after the drag threshold is crossed.
    ///
    /// Args:
    ///     anchor: The pointer x and the roster's base width at the grab.
    ///
    /// Returns:
    ///     Nothing; no repaint, because nothing has moved yet.
    pub(super) fn begin_roster_resize(&mut self, anchor: RosterDragAnchor) {
        self.roster_drag = Some(anchor);
    }

    /// Apply a live roster divider drag: the anchored base width plus the pointer's travel since
    /// the grab, converted from rendered pixels to base units by the current font scale.
    ///
    /// Args:
    ///     pointer_x: Current pointer x, in window pixels.
    ///     cx: View context; the width bag's observer persists and repaints.
    ///
    /// Returns:
    ///     Nothing. A drag with no live anchor is ignored rather than guessed at.
    pub(super) fn drag_roster_col(&mut self, pointer_x: f32, cx: &mut Context<Self>) {
        let Some(anchor) = self.roster_drag else {
            return;
        };
        let scale = design::font_scale(cx);
        let Some(w) = roster_width::dragged(anchor.base_w, anchor.mouse_x, pointer_x, scale) else {
            return;
        };
        let w = self
            .cached_roster_auto_w
            .as_ref()
            .map_or(w, |(widths, _)| widths.visible_base(w, scale));
        self.roster_widths.update(cx, |state, cx| {
            if state.column_widths.get(roster_width::WIDTH_KEY).copied() == Some(w) {
                return;
            }
            state.set_column_width(roster_width::WIDTH_KEY, w);
            cx.notify();
        });
    }

    /// Restore automatic width for the roster column.
    ///
    /// Mirrors the `MoonDataTable` divider gesture: a plain double-click drops the column back
    /// to its default width. One column, so there is no Shift-to-reset-all variant.
    ///
    /// "No stored width" and "stored width equal to the default" are deliberately NOT normalized:
    /// a drag landing exactly on the default persists that number and pins it across a future
    /// change of `DEFAULT_BASE_W`; double-click removes the entry instead, so the column follows
    /// whatever the build's default is. Double-click is the ONLY unset gesture.
    ///
    /// An already-clear bag changes nothing and must NOT notify: the observer would otherwise arm
    /// `layout_dirty` and schedule a layout write for a double-click that did nothing.
    ///
    /// Args:
    ///     cx: View context; the width bag's observer persists and repaints.
    ///
    /// Returns:
    ///     Nothing.
    pub(super) fn reset_roster_col(&mut self, cx: &mut Context<Self>) {
        self.roster_widths.update(cx, |state, cx| {
            if state
                .column_widths
                .remove(roster_width::WIDTH_KEY)
                .is_some()
            {
                cx.notify();
            }
        });
    }

    /// Refill [`AssetsView::cached_roster_auto_w`] when the aggregates it is derived from moved.
    ///
    /// Measures the WIDEST ROW rather than the widest name plus the widest figure: the two cells
    /// belong to one aggregate, and the longest name rarely sits on the row carrying the longest
    /// balance — combining maxima that never coexist would reserve width no row asks for and
    /// starve the wallet columns for nothing. Every row is measured, not only distinct
    /// names, because the figure differs per core even where the name repeats.
    ///
    /// Called from `render`, which is the only place holding both `&mut self` and an `App`;
    /// `rebuild_cache` owns the invalidation but has no context to measure with.
    ///
    /// Args:
    ///     cx: Application context used to measure text and read the active font scale.
    ///
    /// Returns:
    ///     Nothing; a slot that is already filled is left alone.
    pub(super) fn ensure_roster_auto_w(&mut self, cx: &App) {
        // Re-measure when the aggregates moved (`rebuild_cache` cleared the slot) OR when the
        // presentation the measurement was taken under moved — see [`RosterWidthEnv`]. Both are
        // needed: a language switch changes the width without touching the data, and new data
        // changes it without touching the language.
        let env = RosterWidthEnv {
            body_bits: f32::from(design::t_body(cx)).to_bits(),
            ui_bits: f32::from(design::ui_px(cx, 1.0)).to_bits(),
            scale_bits: design::font_scale(cx).to_bits(),
            locale: rust_i18n::locale().to_string(),
        };
        if self
            .cached_roster_auto_w
            .as_ref()
            .is_some_and(|(_, measured_under)| *measured_under == env)
        {
            return;
        }
        let rows = self
            .cached_aggs
            .iter()
            .map(|agg| (agg, self.idle_text(agg.id, cx)));
        self.cached_roster_auto_w = Some((Self::roster_widths_for(rows, cx), env));
    }

    /// Keep a full figure pair and at least eight name glyphs in the narrowest roster.
    fn roster_widths_for<'a>(
        rows: impl Iterator<Item = (&'a CoreAgg, Option<String>)>,
        cx: &App,
    ) -> RosterWidths {
        // Everything on the row that is neither the name nor the figure: its horizontal padding,
        // twice, and the scaled shared gap between the two cells. The resize strip is deliberately NOT
        // added — it is absolutely positioned over the column's right edge, so it consumes no
        // flex space and already sits inside that right padding.
        let chrome = 2.0 * f32::from(design::ui_px(cx, Self::ROSTER_ROW_PAD))
            + f32::from(design::ui_px(cx, Self::ROSTER_ROW_GAP));
        let gap = f32::from(design::ui_px(cx, Self::ROSTER_MARK_GAP));
        let tail = design::mono_body_text_width(cx, "0000…000", FontWeight::NORMAL.0).ceil();
        let mut widest = 0.0_f32;
        let mut minimum = design::font_w_px(cx, roster_width::MIN_BASE_W);
        for (agg, mark) in rows {
            let marker = mark.map_or(0.0, |text| {
                gap + design::mono_caption_text_width(cx, &text, FontWeight::NORMAL.0).ceil()
            });
            let figures = marker + super::balances::figure_width(Some(agg), cx).ceil();
            let name = design::mono_body_text_width(cx, &agg.name, FontWeight::NORMAL.0).ceil();
            widest = widest.max(name + figures);
            minimum = minimum.max(px(name.min(tail) + figures + chrome + 1.0));
        }
        RosterWidths {
            auto_base: roster_width::auto_base(widest, chrome + 1.0, design::font_scale(cx)),
            minimum: minimum.min(design::font_w_px(cx, roster_width::MAX_BASE_W)),
        }
    }

    /// Collapsible Wallets section: a selectable balance-aware core list plus the selected core's
    /// transfer containers, named and shown per exchange. Expanded content shares the available
    /// height.
    ///
    /// Args:
    ///     aggs: Balance aggregates for the cores currently in scope.
    ///     wallets: Transfer-container snapshots for those cores.
    ///     cx: Assets view context.
    ///
    /// Returns:
    ///     The Wallets header and its expanded content, when open.
    pub(super) fn bottom(
        &self,
        aggs: &[CoreAgg],
        wallets: &[WalletColumnSnapshot],
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let facet = design::is_facet(cx);
        // The cached key names the core whose containers were built. It stays authoritative while
        // that core is listed or remains elsewhere in the panel's full scope, so a filtered-out
        // Classic pick keeps its own balances without a highlighted row. A removed core instead
        // falls back to the first listed core for the header, refresh button, and transfers.
        let cached = self.cached_wallet_key.and_then(|(core, ..)| core);
        // A listed or absent cache needs no second canonical ordering pass; only an unlisted cached
        // id must prove that it still exists in the full scope.
        let scope_cores = cached
            .filter(|core| !aggs.iter().any(|agg| agg.id == *core))
            .map(|_| self.scope_cores(self.backend.read(cx)));
        let selected =
            resolve_bottom_wallet_core(cached, aggs, scope_cores.as_deref().unwrap_or_default());
        // Its name, also when the filter has taken its row out of the list.
        let selected_name = selected.and_then(|core| {
            aggs.iter()
                .find(|agg| agg.id == core)
                .map(|agg| agg.name.clone())
                .or_else(|| {
                    scope_cores
                        .as_ref()?
                        .iter()
                        .find(|(id, _)| *id == core)
                        .map(|(_, name)| name.clone())
                })
        });

        // Section header, styled like the Positions and Cores headers.
        let collapsed = self.wallets_collapsed;
        let mut header = h_flex()
            .id("assets-wallets-bar")
            .w_full()
            .flex_none()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(rgb(p.border))
            // Facet skin: the rule above the section fades toward the panel edges.
            .when(facet, |bar| {
                design::facet_top_rule(bar, design::facet_ink(p, design::FACET_PANEL_RULE))
            })
            .child(
                h_flex()
                    .id("assets-wallets-toggle")
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|s| s.text_color(rgb(p.text)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.wallets_collapsed = !this.wallets_collapsed;
                        cx.notify();
                    }))
                    // Passive: the enclosing toggle row owns the click, so the caret must not
                    // take a hitbox of its own and swallow it. Unlike the label beside it this
                    // caret rides the UI slider, not the legacy font-delta channel — it is chrome.
                    .child(
                        MoonDisclosure::glyph(!collapsed)
                            .size(design::DISCLOSURE_GLYPH_MARKER)
                            .box_size(design::DISCLOSURE_BOX),
                    )
                    .child(
                        div()
                            .text_size(design::t_body(cx))
                            .text_color(rgb(p.text_soft))
                            .child(t!("assets.wallets").to_string()),
                    )
                    .tooltip(crate::panels::common::text_tooltip(
                        t!("assets.wallets_hint").to_string(),
                    )),
            )
            // Whose containers are open: the highlighted roster row can be scrolled out of
            // sight, and a transfer must never land on a core the user did not mean.
            .when_some(selected.zip(selected_name), |header, (core, name)| {
                header
                    .child(
                        div()
                            .text_size(design::t_body(cx))
                            .text_color(rgb(p.text_muted))
                            .child("·"),
                    )
                    .child(
                        div()
                            .id("assets-wallets-core")
                            .min_w_0()
                            .truncate()
                            .text_size(design::t_body(cx))
                            .text_color(rgb(p.text))
                            .tooltip(crate::panels::common::text_tooltip_value(name.clone()))
                            .child(covered_name(Alias::Core(core), name)),
                    )
            })
            .child(div().flex_1());
        if let Some(core) = selected {
            header = header.child(
                MoonButton::new("assets-refresh-transfer")
                    .ghost()
                    .label("↻")
                    .tooltip(t!("assets.refresh_hint").to_string())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Err(error) =
                            this.backend.read(cx).session.refresh_transfer_assets(core)
                        {
                            log::warn!(
                                "assets refresh failed for {}: {error}",
                                moon_core::feed::core_label(core)
                            );
                            window
                                .push_notification(MoonNotification::error(error.to_string()), cx);
                        }
                        let backend = this.backend.clone();
                        this.rebuild_cache(backend.read(cx));
                        cx.notify();
                    }))
                    .render(),
            );
        }
        // Display preferences of the core list below. Beside the refresh button rather than in the
        // panel toolbar: it configures this section, and the dock toolbar is shared with the
        // table-only Classic tab, which has no wallet section to configure.
        header = header.child(self.wallet_settings_popover(p, cx));
        if collapsed {
            return v_flex().w_full().flex_none().child(header);
        }

        // Left column: core names with free and total USDT balances. Grouped under exchange
        // headings, or one flat roster in core order when the section's gear turns grouping off.
        let mut list = v_flex().w_full().gap_0();
        if self.group_by_venue(cx) {
            let venues = self.backend.read(cx).session.core_venues();
            let sections = moon_core::session::core_order::exchange_sections(
                aggs.iter()
                    .enumerate()
                    .map(|(index, agg)| (index, venues.get(&agg.id))),
            );
            for (venue, members) in sections {
                let label = crate::controls::venue_section_label(venue);
                let logo = self
                    .exchange_logos_ready
                    .then_some(venue)
                    .flatten()
                    .and_then(|venue| venue.brand())
                    .and_then(crate::media::exchange_logos::exchange_logo);
                let heading_id = SharedString::from(match venue {
                    Some(venue) => format!("asset-exchange-{}-{}", venue.id.code, venue.id.dex),
                    None => "asset-exchange-unknown".to_string(),
                });
                list = list.child(
                    h_flex()
                        .id(heading_id)
                        .w_full()
                        .h(design::fit_h_px(cx, 23.0, 14.0, 4.5))
                        .items_center()
                        .gap(design::ui_px(cx, 6.0))
                        .px(design::ui_px(cx, 8.0))
                        .bg(design::moon_alpha(p.panel_high, 0.72))
                        .border_b_1()
                        .border_color(rgb(p.border_soft))
                        // Facet skin: the heading is lit from its top edge instead of filled,
                        // over a rule that fades toward the column's edges.
                        .when(facet, |heading| {
                            design::facet_bottom_rule(
                                heading.bg(design::facet_sheen(p, design::FACET_SECTION_SHEEN)),
                                design::facet_ink(p, design::FACET_PANEL_RULE),
                            )
                        })
                        .text_size(design::t_caption(cx))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.text_muted))
                        .when_some(logo, |row, logo| {
                            row.child(
                                img(logo)
                                    .flex_none()
                                    .w(design::ui_px(cx, 13.0))
                                    .h(design::ui_px(cx, 13.0))
                                    .rounded(design::ui_px(cx, 2.0)),
                            )
                        })
                        .child(crate::problem_report::covers::covered_if(
                            venue.is_some_and(crate::problem_report::covers::private_venue),
                            div().min_w_0().truncate().child(label),
                        )),
                );
                for index in members {
                    list = list.child(self.wallet_core_row(&aggs[index], selected, p, cx));
                }
            }
        } else {
            for agg in aggs {
                list = list.child(self.wallet_core_row(agg, selected, p, cx));
            }
        }

        // Style the left container like the wallet columns, including the same `shell_high` header,
        // so the expanded section reads as four matching vertical containers.
        //
        // Roughly 420 rather than 240 rendered pixels at the shipped default font delta: core
        // names here are the user's own free text and run long (`Sample Desk ~ S-HL / ACCOUNT No 38
        // L`), while the free/total pair beside them already takes roughly half the column — so at
        // 240, and still at 300, the name truncated to a few characters plus an ellipsis. A roster
        // you cannot read by name cannot be used to pick a transfer host, which is the column's
        // whole purpose.
        //
        // The wallet columns pay for it and that is the right trade: they are a `flex_1`
        // remainder, so widening this one narrows them evenly, and they are routinely near-empty
        // (a core holds a handful of currencies) while this column is never empty.
        //
        // Those two numbers now live as `roster_width::{DEFAULT_BASE_W, MIN_BASE_W}` (base,
        // unscaled units — see that module) rather than as the fixed law above: the column tracks
        // the legacy font-delta channel like every other metric in the panel, and the user can
        // drag it wider himself via the resize handle at its right edge, with the result
        // persisted.
        //
        // And the DEFAULT is now measured rather than fixed. 420 px was chosen against the names
        // above, but a name is the user's own free text: at the shipped width every row read
        // `Demo Fund ~ EX-X / SUBACCOUNT (…`, ellipsized exactly at the sub-account that says which
        // row it is, while the wallet columns beside it held one short entry each. The
        // column is sized to its widest name plus the figure it must not overlap, floored at the
        // shipped width and capped at `MAX_BASE_W` (`roster_width::auto_base`); a stored drag
        // still wins, and double-click drops back onto this measurement.
        //
        // Measured once per aggregate rebuild by `ensure_roster_auto_w`, which `render` calls
        // before it reaches this section; an empty slot here means the section is being drawn
        // outside that path, and the shipped default is the honest answer rather than a guess.
        let widths = self.cached_roster_auto_w.as_ref().map_or_else(
            || Self::roster_widths_for(std::iter::empty(), cx),
            |(widths, _)| *widths,
        );
        let base_w =
            roster_width::resolved(&self.roster_widths.read(cx).column_widths, widths.auto_base);
        let base_w = widths.visible_base(base_w, design::font_scale(cx));
        let left = v_flex()
            .absolute()
            .size_full()
            .border_r_1()
            .border_color(rgb(p.border))
            // Facet skin: the rule between the roster and the wallets fades toward its ends.
            .when(facet, |column| {
                design::facet_right_rule(column, design::facet_ink(p, design::FACET_PANEL_RULE))
            })
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .px(design::ui_px(cx, 6.0))
                    .py(design::ui_px(cx, 3.0))
                    // Facet skin: column headings carry no fill of their own.
                    .when(!facet, |el| el.bg(rgb(p.shell_high)))
                    .text_size(design::t_body(cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text_soft))
                    .child(t!("assets.cores_free_total").to_string()),
            )
            .child(
                div()
                    .id("asset-core-list")
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .child(list),
            )
            .child(roster_resize_handle(base_w, p, cx));

        // Right side: the selected core's wallet containers, named by its exchange.
        let right = match selected {
            Some(core) => self.wallets_section(core, wallets, cx).into_any_element(),
            None => div()
                .p_4()
                .text_color(rgb(p.text_muted))
                .child(t!("assets.no_cores").to_string())
                .into_any_element(),
        };

        // Let the expanded section share flexible height while keeping headers and a few rows visible.
        //
        // 240 rather than 160: at 160 the section header, the four container headers and the
        // horizontal rule ate most of the box, leaving barely one coin row per wallet — which reads
        // as "this core holds nothing" rather than as a squeezed list. The floor exists so the
        // section stays USABLE when the table above claims the rest, and a floor that hides the
        // rows is not doing that job.
        v_flex()
            .w_full()
            .flex_1()
            .min_h(px(240.0))
            .child(header)
            .child(
                wallet_panes(left.into_any_element(), right, base_w, widths.minimum, cx)
                    .border_t_1()
                    .border_color(rgb(p.border))
                    .when(facet, |row| {
                        design::facet_top_rule(row, design::facet_ink(p, design::FACET_PANEL_RULE))
                    }),
            )
    }
}

/// Wrap the wallet containers below the roster when the two would collide.
/// Absolute contents give both scrolling panes equal height when they share two lines.
fn wallet_panes(
    left: AnyElement,
    right: AnyElement,
    base_w: f32,
    minimum: Pixels,
    cx: &App,
) -> Div {
    h_flex()
        .w_full()
        .flex_1()
        .min_h_0()
        .flex_wrap()
        .items_stretch()
        .child(
            div()
                .relative()
                .debug_selector(|| "asset-roster-pane".into())
                .w(design::font_w_px(cx, base_w))
                .min_w(minimum)
                .flex_grow_0()
                .flex_shrink_1()
                .child(left),
        )
        .child(
            div()
                .relative()
                .debug_selector(|| "asset-wallet-pane".into())
                .flex_1()
                .min_w(design::font_w_px(cx, roster_width::MIN_BASE_W))
                .child(div().absolute().size_full().child(right)),
        )
}

/// Resolve the wallet host from the cache, visible aggregates, and full panel scope.
///
/// Args:
///     cached: Core whose wallet snapshots were cached, if any.
///     aggs: Currently listed core balances in canonical order.
///     scope_cores: Every known core in the panel's scope, including filtered-out Classic picks.
///
/// Returns:
///     The cached core while it remains known, otherwise the first listed core, or `None` when the
///     list is empty.
fn resolve_bottom_wallet_core(
    cached: Option<CoreId>,
    aggs: &[CoreAgg],
    scope_cores: &[(CoreId, String)],
) -> Option<CoreId> {
    cached
        .filter(|core| {
            aggs.iter().any(|agg| agg.id == *core) || scope_cores.iter().any(|(id, _)| id == core)
        })
        .or_else(|| aggs.first().map(|agg| agg.id))
}

/// When a wallet list arrived, as the idle-money mark and the footer tooltip show it.
///
/// A time of day alone would read the same for a list fetched yesterday as for one fetched a
/// minute ago, so another day's time carries its date. The zone is the header clock's and "today"
/// is read now, both at the moment of the call: neither moves with the panel's data.
///
/// Args:
///     at_ms: Unix-ms the list arrived.
///     b: Backend, for the header clock zone.
///
/// Returns:
///     `14:05`, or `21.11 14:05` for another day; `None` for a time that cannot be shown.
fn as_of_text(at_ms: i64, b: &Backend) -> Option<String> {
    let zone = moon_core::util::display_time::zone_or_utc(b.header_clock_zone());
    let now_secs = moon_core::util::now_unix_ms_i64() / 1000;
    let text = moon_core::util::display_time::format_short_minute(at_ms / 1000, &zone, now_secs);
    (!text.is_empty()).then_some(text)
}

/// Text of an idle-money mark: each unused wallet by its name on the core's exchange and its value.
///
/// Args:
///     mark: The account's unused wallets.
///     brand: Exchange of the core carrying the mark, which names the wallets.
///
/// Returns:
///     `Funding 120.00$`, or `Spot 40.00$ · Quarterly 12.00$` when several wallets hold money.
fn idle_mark_text(mark: &super::idle::IdleMark, brand: Option<moon_core::venue::Brand>) -> String {
    mark.wallets
        .iter()
        .map(|wallet| {
            format!(
                "{} {}",
                super::wallets::wallet_kind_label(wallet.kind, brand),
                money(wallet.value)
            )
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Build the divider strip pinned to the roster column's right edge.
///
/// This function already has a `Context<AssetsView>` (it is called from within `bottom()`), so
/// its handlers use `cx.listener` directly instead of `window.listener_for`.
///
/// Args:
///     anchor_base: The roster's current BASE (pre-drag) width, baked in as the drag's starting
///         point.
///     p: Active Moon palette.
///     cx: Assets view context, for the listeners and the entity id the drag payload guards with.
///
/// Returns:
///     An absolutely-positioned grab strip anchored to the roster's right edge.
fn roster_resize_handle(anchor_base: f32, p: MoonPalette, cx: &Context<AssetsView>) -> AnyElement {
    let view = cx.entity();
    let view_id = view.entity_id();
    let begin_view = view.downgrade();

    div()
        .id("assets-roster-resize")
        .absolute()
        .right(px(0.0))
        .top(px(0.0))
        .bottom(px(0.0))
        .w(design::ui_px(cx, 6.0))
        // MANDATORY: behind this strip sit the header, the `overflow_y_scroll` list and the
        // roster rows whose `on_click` selects a transfer host. Without it, grabbing the divider
        // re-selects a core instead of starting a drag.
        .occlude()
        .cursor(CursorStyle::ResizeColumn)
        .hover(move |style| style.bg(design::moon_alpha(p.accent, 0.14)))
        .tooltip(crate::panels::common::text_tooltip(
            t!("assets.roster_resize").to_string(),
        ))
        // One column, so no Shift variant: there is nothing else to reset and the tooltip
        // must not promise one.
        .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
            if event.click_count() >= 2 {
                this.reset_roster_col(cx);
            }
        }))
        .on_drag(
            RosterResizeDrag { view: view_id },
            move |drag, _, window, app| {
                // Runs exactly ONCE, at drag start, past GPUI's drag threshold. Capturing the
                // anchor here is what keeps the arithmetic independent of a cell origin that
                // relayout moves.
                let mouse_x = f32::from(window.mouse_position().x);
                if let Some(view) = begin_view.upgrade() {
                    view.update(app, |this, _| {
                        this.begin_roster_resize(RosterDragAnchor {
                            mouse_x,
                            base_w: anchor_base,
                        });
                    });
                }
                app.new(|_| drag.clone())
            },
        )
        .on_drag_move(cx.listener(
            move |this, event: &DragMoveEvent<RosterResizeDrag>, _window, cx| {
                // Copy out of the payload before touching `cx` again: `drag` borrows from it.
                let owner = event.drag(cx).view;
                if owner != cx.entity_id() {
                    return;
                }
                this.drag_roster_col(f32::from(event.event.position.x), cx);
            },
        ))
        .into_any_element()
}

/// Define the visible Moonbot Assets columns, action buttons included.
///
/// This shared multi-core panel adds a Core column on the left; Moonbot's window is per-core. Which
/// columns appear — the buttons among them — comes from the field selector ([`super::columns`]).
fn assets_columns(visible: &[AssetCol]) -> Vec<MoonDataTableColumn> {
    visible.iter().map(|c| c.column()).collect()
}

/// Use the owning panel's block and column state for the current scope.
///
/// `visible` is the field set in canonical order; the row builder emits its cells in exactly that
/// order, so a hidden field costs no cell.
pub(super) fn assets_table(
    id: &'static str,
    rows: Rc<Vec<AssetEntry>>,
    order_marks: Rc<super::collect::OrderMarks>,
    visible: Rc<Vec<AssetCol>>,
    panel: &AssetsView,
    empty_msg: String,
    cx: &Context<AssetsView>,
) -> impl IntoElement {
    let empty = rows.is_empty();
    let row_count = rows.len();
    let view = cx.entity();
    let sort_view = cx.entity();
    let table_rows = rows.clone();
    let p = MoonPalette::active(cx);
    let row_cols = visible.clone();

    crate::panels::common::whole_rows::host(
        SharedString::from(format!("{id}-host")),
        empty,
        empty_msg,
        p,
        (&panel.backend, &panel.block),
        None,
        MoonDataTable::new(id, row_count, move |ix, _window, app| {
            let e = &table_rows[ix];
            // Hyperliquid orders and catalog markets use indexed names such as `@151`, while
            // transfer-wallet rows expose canonical token names. Coin matching bridges the two
            // representations when marking a row as being sold.
            let on_sale = order_marks.selling(e);
            let open_orders = order_marks.open_orders(e);
            let row = assets_row(e, &row_cols, &view, p, on_sale, open_orders, app);
            #[cfg(test)]
            let row = crate::panels::common::whole_rows::observe(ix, row);
            row
        })
        .columns(assets_columns(&visible))
        .state(&panel.table_state)
        .style(design::table_style(p))
        // A header click re-sorts the cached rows; the action column is not sortable.
        .on_sort(move |key, ascending, _window, app| {
            let key = key.to_string();
            sort_view.update(app, |this, cx| this.set_sort(&key, ascending, cx));
        }),
    )
}

/// Build one table row using `display_value` for both the value cell and footer-compatible data.
///
/// `visible` is the field set in canonical order, so the row emits exactly the cells the columns
/// declare — including the action buttons, which the selector can turn off like any other field.
fn assets_row(
    e: &AssetEntry,
    visible: &[AssetCol],
    view: &Entity<AssetsView>,
    p: MoonPalette,
    on_sale: bool,
    open_orders: usize,
    cx: &App,
) -> MoonDataRow {
    let is_position = e.row.pos_size != 0.0;
    let cells: Vec<MoonDataCell> = visible
        .iter()
        .map(|col| match col {
            // Classic clicks toggle the retained one-core filter; Auto clicks select the workspace
            // core and repeating the active core is a no-op.
            AssetCol::Core => MoonDataCell::element(core_cell(e, view, p)),
            // Clicking the ticker opens its market on Main using the row's core, as in Orders and
            // Report.
            AssetCol::Coin => {
                MoonDataCell::element(coin_cell(e, view, p, on_sale, open_orders, cx))
            }
            // For spot, show the full held balance: free plus the amount locked in open sell orders.
            // Like Moonbot, this keeps a holding with TP orders visible instead of showing its
            // near-zero free amount. For futures, show the remaining position and its notional at
            // market price in the USD-stable quote currency. `fmt::qty` uses magnitude-bounded
            // precision from tenths through thousandths rather than adaptive formatting.
            // An inverse position the feed could not price carries a `NaN` size: a dash, like its
            // value, rather than the literal "NaN".
            AssetCol::Qty => match super::columns::row_qty(e) {
                qty if qty.is_finite() => private_cell(Kind::Sum, moon_core::util::fmt::qty(qty)),
                _ => MoonDataCell::text("–").tone(MoonTone::Muted),
            },
            // The amount no open order holds; a position has no free amount of its own.
            AssetCol::Free => match e.free {
                Some(free) => private_cell(Kind::Sum, moon_core::util::fmt::qty(free.qty())),
                None => MoonDataCell::text("–").tone(MoonTone::Muted),
            },
            // The value column and the footer's Σ read the SAME field — see
            // `AssetEntry::display_value`. A dash, never `inf,0$`: a broken price must not read as
            // an astronomically valuable row, and the same non-finite check keeps that row out of Σ
            // with the footer saying so.
            AssetCol::Value => {
                private_cell(Kind::Sum, super::balances::money_or_dash(e.display_value))
            }
            AssetCol::Pnl => pnl_cell(e, p),
            AssetCol::Actions => actions_cell(e, view, is_position),
        })
        .collect();
    // SELL belongs to the ticker. MoonDataTable owns the single clicked-row selection.
    MoonDataRow::new(cells)
}

/// Build the unrealized-PnL cell as a signed green or red amount.
///
/// The number comes straight from `AssetRow::pnl_usdt`, which the FEED computes once per snapshot
/// as `(mark − entry) × size` per position leg (`moon_core::feed::assets`) and converts into USDT.
/// Recomputing it here would put the same arithmetic on a per-frame path for no new information,
/// and would risk drifting away from the figure the Orders panel shows.
///
/// [`super::columns::pnl_display`] decides whether there is anything to show at all: a spot balance
/// has no unrealized PnL, and neither a missing entry price nor an unknown quote rate may print as
/// a confident `0.00`. Those all get a muted dash, but only the spot-balance dash claims that
/// specific cause; the PnL sort orders every unavailable value the same way.
fn pnl_cell(e: &AssetEntry, p: MoonPalette) -> MoonDataCell {
    // Fixed decimals without `$`, through the same helper as the Orders PnL column so the two
    // columns cannot drift — this is a currency amount, not an adaptive price. The helper also
    // owns the `-0.0` case this cell used to special-case by hand: it classifies the sign from the
    // ROUNDED value, so a short resting exactly at its entry renders an unsigned `0.00`.
    match super::columns::pnl_display(e)
        .and_then(|v| fmt::signed_fixed(v, moon_core::feed::order_math::MONEY_DECIMALS))
    {
        Some((text, sign)) => private_cell(Kind::Sum, text)
            .tone(design::delta_tone(sign))
            .weight(500.0),
        None if e.row.pos_size == 0.0 && e.row.listed == 1 => MoonDataCell::element(
            div()
                .id(SharedString::from(format!(
                    "asset-pnl-tip-{}-{}-{}",
                    e.core, e.row.market, e.row.coin
                )))
                .w_full()
                .h_full()
                .flex()
                .items_center()
                .justify_end()
                .text_color(rgb(MoonTone::Muted.color(p)))
                .child("–")
                .tooltip(crate::panels::common::text_tooltip(
                    t!("assets.pnl.spot_unavailable").to_string(),
                )),
        ),
        None => MoonDataCell::text("–").tone(MoonTone::Muted),
    }
}

/// Render a muted core-name cell that targets the row's core when clicked.
///
/// Classic toggles the retained one-core filter back to All on a repeated click. Auto ignores the
/// shortcut because only the Shell rail selects a workspace core. The coin context menu belongs to
/// the ticker cell rather than this one.
fn core_cell(
    e: &AssetEntry,
    view: &Entity<AssetsView>,
    p: MoonPalette,
) -> impl IntoElement + 'static {
    let core = e.core;
    let view = view.clone();
    div()
        .id(SharedString::from(format!(
            "asset-core-cell-{core}-{}",
            e.row.market
        )))
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .cursor_pointer()
        // Inherit font family and size from the MoonUI cell style fixed in `9a33dbf`.
        .text_color(rgb(MoonTone::Muted.color(p)))
        .child(covered_name(Alias::Core(core), e.core_name.clone()))
        .on_click(move |_, _window, app| {
            view.update(app, |this, cx| this.filter_to_core(core, cx));
        })
}

/// Render the base-coin ticker cell, opening its chart on Main with the row's core when clicked.
///
/// This follows the Orders ticker behavior. `on_sale` adds a blue Info-tone `SELL` badge when the
/// coin has an active sell order; `open_orders` adds a muted count of the open orders behind the
/// row ([`super::collect::OrderMarks::open_orders`]), so a balance whose free amount sits below its
/// total says why, and a quiet row says there is nothing working on it.
fn coin_cell(
    e: &AssetEntry,
    view: &Entity<AssetsView>,
    p: MoonPalette,
    on_sale: bool,
    open_orders: usize,
    cx: &App,
) -> impl IntoElement + 'static {
    let coin = e.row.coin.clone();
    let core = e.core;
    let market = e.row.market.clone();
    let view = view.clone();
    let view_menu = view.clone();
    let coin_menu = coin.clone();
    let market_menu = market.clone();
    // Use an `assets/coins` icon when available; omit both icon and reserved space otherwise because
    // the narrow ticker column relies on table alignment.
    let icon = crate::media::coin_icons::coin_icon(&coin);
    div()
        .id(SharedString::from(format!(
            "asset-coin-{core}-{}",
            e.row.market
        )))
        .w_full()
        .h_full()
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .when_some(icon, |el, tex| {
            el.child(img(tex).w(px(14.0)).h(px(14.0)).flex_none())
        })
        // Inherit ticker font family and size from the MoonUI cell style fixed in `9a33dbf`.
        .text_color(rgb(MoonTone::Accent.color(p)))
        .font_weight(FontWeight::MEDIUM)
        .child(coin)
        .when(on_sale, |el| {
            // Caption-sized so it stays smaller than the ticker cell's inherited body text.
            el.child(
                MoonText::new("SELL")
                    .color(MoonTone::Info.color(p))
                    .rendered_metrics(design::text_metrics(cx, -2.0, 14.0))
                    .weight(600.0)
                    .mono(true)
                    .uppercase(false)
                    .render(),
            )
        })
        .when(open_orders > 0, |el| {
            el.child(
                div()
                    .id(SharedString::from(format!(
                        "asset-orders-{core}-{}",
                        e.row.market
                    )))
                    .child(
                        MoonText::new(open_orders.to_string())
                            .color(MoonTone::Muted.color(p))
                            .rendered_metrics(design::text_metrics(cx, -2.0, 14.0))
                            .weight(600.0)
                            .mono(true)
                            .uppercase(false)
                            .render(),
                    )
                    .tooltip(crate::panels::common::text_tooltip(
                        t!("assets.orders.open_tip", n = open_orders).to_string(),
                    )),
            )
        })
        .on_click(move |_, _window, app| {
            if market.is_empty() {
                return; // A balance-only row has no market to open.
            }
            view.update(app, |this, cx| {
                let workspace_group = match &this.scope {
                    AssetsScope::Group(group) => Some(group.as_str()),
                    AssetsScope::All => None,
                };
                this.backend.update(cx, |b, bcx| {
                    if b.open_on_main_if_authorized(workspace_group, (core, market.clone()), false)
                    {
                        bcx.notify();
                    }
                });
            });
        })
        // Right-click opens the shared navigation and scoped-core blacklist menu; balance rows
        // provide no strategy or order context.
        .on_mouse_down(
            MouseButton::Right,
            move |e: &MouseDownEvent, window, app| {
                open_asset_coin_menu(
                    core,
                    market_menu.clone(),
                    coin_menu.clone(),
                    &view_menu,
                    e.position,
                    window,
                    app,
                );
            },
        )
}

/// Render the Market Sell and Order actions for a sellable asset row.
///
/// The cell is populated for an open position or positive spot balance only when its resolved
/// market exists on the core. An unavailable action leaves a blank cell with a cause-specific
/// tooltip. `Order` follows Moonbot's own row button, which forks on the engine: on a POSITION
/// row the core cancels its own sells on the market and places a limit close for the whole
/// position (one command, no window); on a SPOT holding it opens the order window in SELL mode —
/// the Active Order editor when the market has a live order, the sell dialog otherwise
/// (`spot_order.rs`).
fn actions_cell(e: &AssetEntry, view: &Entity<AssetsView>, is_position: bool) -> MoonDataCell {
    // An open position or positive spot balance is sellable only when its `<coin><quote>` market
    // actually exists on the core. For example, a USDC account may have no USDTUSDC market.
    let sellable = is_position || super::columns::row_qty(e) > 0.0;
    if !sellable || e.row.market.is_empty() || !e.market_exists {
        let tooltip = if !sellable {
            t!("assets.actions.unavailable_qty", coin = e.row.coin.as_str()).to_string()
        } else if e.row.market.is_empty() {
            t!(
                "assets.actions.unavailable_market_identity",
                coin = e.row.coin.as_str()
            )
            .to_string()
        } else {
            t!(
                "assets.actions.unavailable_market_catalog",
                market = e.row.market.trim(),
            )
            .to_string()
        };
        return MoonDataCell::element(
            div()
                .id(SharedString::from(format!(
                    "asset-actions-tip-{}-{}-{}",
                    e.core, e.row.market, e.row.coin
                )))
                .w_full()
                .h_full()
                .tooltip(crate::panels::common::text_tooltip(tooltip)),
        );
    }
    let core = e.core;
    let market = e.row.market.clone();
    let msell_id = SharedString::from(format!("asset-msell-{core}-{market}"));
    let order_id = SharedString::from(format!("asset-order-{core}-{market}"));
    let view_ms = view.clone();
    let view_order = view.clone();
    let market_ms = market.clone();
    let coin_ms = e.row.coin.clone();
    let coin_order = e.row.coin.clone();
    // A position closes through its own command and carries no quantity; a spot holding sells this
    // one, which rides as the order size unchanged.
    let spot_qty = e.free;
    let locked = spot_qty.is_some_and(|amount| !amount.qty().is_finite() || amount.qty() <= 0.0);
    let el = h_flex()
        .w_full()
        .h_full()
        .items_center()
        .justify_end()
        .gap(px(4.0))
        .child(
            MoonButton::new(msell_id)
                .label(t!("assets.market_sell").to_string())
                .size(MoonSize::Xs)
                .variant(MoonButtonVariant::Danger)
                .disabled(locked)
                .when(locked, |button| {
                    button.tooltip(t!("assets.insufficient_free").to_string())
                })
                .on_click(move |_, window, app| {
                    // Require confirmation before the irreversible market close; only the dialog's
                    // Yes button submits the sale.
                    open_market_sell_confirm(
                        view_ms.clone(),
                        core,
                        market_ms.clone(),
                        spot_qty.map_or(Sale::Close, Sale::Spot),
                        coin_ms.clone(),
                        window,
                        app,
                    );
                })
                .render(),
        )
        .child(
            MoonButton::new(order_id)
                .label(t!("assets.order").to_string())
                .size(MoonSize::Xs)
                .variant(MoonButtonVariant::Soft)
                .tooltip(if is_position {
                    t!("assets.order_hint", coin = coin_order.as_str()).to_string()
                } else {
                    t!("assets.order_hint_spot", coin = coin_order.as_str()).to_string()
                })
                .on_click(move |_, window, app| {
                    if let Some(holding) = spot_qty {
                        super::spot_order::open_spot_order(
                            view_order.clone(),
                            core,
                            market.clone(),
                            coin_order.clone(),
                            holding,
                            window,
                            app,
                        );
                        return;
                    }
                    let b = view_order.read(app).backend.read(app);
                    if needs_start_warning(b.session.core_run_state(core)) {
                        open_market_sell_confirm(
                            view_order.clone(),
                            core,
                            market.clone(),
                            Sale::LimitClose,
                            coin_order.clone(),
                            window,
                            app,
                        );
                        return;
                    }
                    let res = view_order
                        .read(app)
                        .backend
                        .clone()
                        .update(app, |b, _| limit_close(b, core, &market));
                    let note = match res {
                        Ok(()) => MoonNotification::info(
                            t!("assets.order_sent", coin = coin_order.as_str()).to_string(),
                        ),
                        Err(err) => {
                            log::warn!("assets limit close position {market} failed: {err:#}");
                            MoonNotification::warning(
                                t!("assets.order_failed", coin = coin_order.as_str()).to_string(),
                            )
                        }
                    };
                    window.push_notification(note, app);
                })
                .render(),
        );
    MoonDataCell::element(el)
}

/// A stopped core can resume trading before the sale succeeds. Unconfirmed run state
/// needs the same conditional warning, but an offline core cannot accept the action.
pub(super) fn needs_start_warning(run: moon_core::session::CoreRunState) -> bool {
    run.online && !(run.started_confirmed && run.started == Some(true))
}

/// Keep the pause warning in the normal dialog flow so it wraps above the action.
pub(super) fn start_warning() -> impl IntoElement {
    div().w_full().child(t!("assets.start_warning").to_string())
}

#[derive(Clone, Copy)]
enum Sale {
    Spot(super::collect::SpotAmount),
    Close,
    LimitClose,
}

/// Carry a position's existing stops onto the replacement limit on either confirmation path.
fn limit_close(b: &mut Backend, core: CoreId, market: &str) -> anyhow::Result<()> {
    let carried = b.queue_position_stop_carry(core, market);
    b.session
        .limit_close_position(core, market.to_string(), carried)
}

/// Why a confirmed Market Sell was not sent, so the window can name the guard that stopped it.
enum MarketSellRefusal {
    /// Navigation removed the captured core from the panel's live scope.
    ScopeChanged,
    /// No live price, and `TDoSellOrderCommand` has no market-order flag to send instead: a
    /// priceless order is the very input that made the core invent a quantity of its own.
    NoPrice,
    /// The balance fell below the confirmed amount.
    InsufficientFree,
    /// Trading stopped after the confirmation was drawn.
    Stopped,
    /// The core or its local command channel was unavailable.
    NotSent,
}

impl MarketSellRefusal {
    /// The localized warning shown to whoever pressed Yes.
    fn message(&self) -> String {
        match self {
            Self::ScopeChanged => t!("assets.market_sell_scope_changed").to_string(),
            Self::InsufficientFree => t!("assets.insufficient_free").to_string(),
            Self::Stopped => t!("assets.start_warning").to_string(),
            Self::NoPrice => t!("assets.market_sell_no_price").to_string(),
            Self::NotSent => t!("core_expert.svc_not_sent").to_string(),
        }
    }
}

/// Decide whether a confirmation captured for one core still has dispatch authority.
///
/// Args:
///     scope: Persistent host authority; the global Assets window is deliberately unrestricted.
///     effective_core_ids: Group panel's current Classic or Auto scope at dispatch time.
///     core: Core captured when the confirmation dialog opened.
///
/// Returns:
///     `true` for global Assets or while the captured core remains in the live group scope.
fn market_sell_core_is_authorized(
    scope: &AssetsScope,
    effective_core_ids: Option<&[CoreId]>,
    core: CoreId,
) -> bool {
    matches!(scope, AssetsScope::All)
        || effective_core_ids.is_some_and(|cores| cores.contains(&core))
}

impl AssetsView {
    /// Validate the dialog's account and read the balance from that same process.
    pub(super) fn sale_core<'a>(
        &self,
        b: &'a Backend,
        core: CoreId,
        incarnation: Option<u64>,
    ) -> Option<&'a moon_core::session::store::CoreData> {
        let scope = self.effective_scope(b);
        if !market_sell_core_is_authorized(
            &self.scope,
            scope.as_ref().map(|scope| scope.ids()),
            core,
        ) {
            return None;
        }
        let data = b.session.store().core(core)?;
        (data.operation_incarnation() == incarnation?).then_some(data)
    }
}

/// A position close takes the actual position at execution, including both legs of a hedge.
pub(super) fn close_question(row: Option<&AssetRow>, coin: &str, limit: bool) -> String {
    let mut question = if limit {
        t!("assets.order_hint", coin = coin).to_string()
    } else {
        t!("assets.close_position").to_string()
    };
    if let Some(row) = row {
        let sizes = match row.hedge {
            Some((long, short)) if long.is_finite() && short.is_finite() => {
                format!(
                    "{} {long} / {} {short}",
                    t!("report.side.long"),
                    t!("report.side.short")
                )
            }
            None if row.pos_size.is_finite() && row.pos_size != 0.0 => {
                let side = if row.pos_size < 0.0 {
                    t!("report.side.short")
                } else {
                    t!("report.side.long")
                };
                format!("{side} {}", row.pos_size.abs())
            }
            _ => return question,
        };
        question.push_str(&format!(" ≈ {sizes} {coin}"));
    }
    question
}

/// Confirm a market sale or a limit close that could restart a paused core.
///
/// Only Yes submits the action. A group-owned dialog revalidates its captured core against
/// the effective workspace scope. A spot sale also requires a live price and free balance.
///
/// Args:
///     view: Assets entity retaining host scope and Backend authority.
///     core: Core captured from the rendered row.
///     market: Resolved market submitted on confirmation.
///     sale: Spot quantity or the kind of position close being confirmed.
///     coin: Display token interpolated into the confirmation question.
///     window: Window that owns the unique dialog and refusal notification.
///     app: Application context used to build the dialog.
///
/// Returns:
///     Nothing; every refusal closes with a visible warning and sends no command.
fn open_market_sell_confirm(
    view: Entity<AssetsView>,
    core: CoreId,
    market: String,
    sale: Sale,
    coin: String,
    window: &mut Window,
    app: &mut App,
) {
    let b = view.read(app).backend.read(app);
    let incarnation = b
        .session
        .store()
        .core(core)
        .map(|data| data.operation_incarnation());
    window.open_unique_moon_dialog(
        "assets-market-sell-confirm",
        app,
        move |dialog, _window, cx| {
            let p = MoonPalette::active(cx);
            let confirm_view = view.clone();
            let market_c = market.clone();
            let coin_c = coin.clone();
            let b = view.read(cx).backend.read(cx);
            let warned = needs_start_warning(b.session.core_run_state(core));
            let question = if let Sale::Spot(amount) = sale {
                let qty = amount.qty();
                let mut question =
                    t!("assets.market_sell_q", coin = format!("{qty} {coin}")).to_string();
                if let Some(price) = super::spot_order::live_price(b, core, &market) {
                    let quote = b.session.market_source().market_label(core, &market).quote;
                    question.push_str(&format!(" ≈ {} {quote}", fmt::qty(qty * price)));
                }
                question
            } else {
                let row = b
                    .session
                    .store()
                    .core(core)
                    .and_then(|data| data.assets.rows.iter().find(|row| row.market == market));
                close_question(row, &coin, matches!(sale, Sale::LimitClose))
            };
            let destination = format!(
                "{} · {market}",
                moon_core::feed::core_label(core).identity()
            );
            dialog
                .w(px(320.0))
                .close_button(true)
                .overlay(true)
                .overlay_closable(true)
                // Facet skin: no override, so MoonUI's popup surface shows.
                .when(!design::is_facet(cx), |dialog| {
                    dialog.bg(rgb(p.shell_high)).border_color(rgb(p.border))
                })
                .rounded(design::r_container(cx))
                .text_color(rgb(p.text))
                .header(
                    div()
                        .w_full()
                        .py_2()
                        .border_b_1()
                        .border_color(rgb(p.border))
                        // Facet skin: the rule under the title fades toward the dialog's edges.
                        .when(design::is_facet(cx), |header| {
                            design::facet_bottom_rule(
                                header,
                                design::facet_ink(p, design::FACET_PANEL_RULE),
                            )
                        })
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if matches!(sale, Sale::LimitClose) {
                            t!("assets.order").to_string()
                        } else {
                            t!("assets.market_sell_confirm").to_string()
                        }),
                )
                .content(move |content, _window, cx| {
                    let p = MoonPalette::active(cx);
                    content.child(
                        v_flex()
                            .gap_2()
                            .child(destination.clone())
                            // MIXED NODE: `assets.market_sell_q` welds the COIN TICKER into the
                            // question, and a ticker must read the same here as in the table the
                            // user just came from. Half a node cannot be styled, so the value wins.
                            .font_family(design::mono())
                            .text_size(design::t_body(cx))
                            .text_color(rgb(p.text))
                            .child(question.clone())
                            .when(warned, |body| body.child(start_warning())),
                    )
                })
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .justify_end()
                        .child(
                            MoonButton::new("assets-msell-no")
                                .outline()
                                .label(format!("  {}  ", t!("dialogs.no")))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                })
                                .render(),
                        )
                        .child(
                            MoonButton::new("assets-msell-yes")
                                .variant(MoonButtonVariant::Danger)
                                .label(format!("  {}  ", t!("dialogs.yes")))
                                .on_click(move |_, window, cx| {
                                    let refusal = confirm_view.update(cx, |this, cx| {
                                        let b = this.backend.read(cx);
                                        let Some(data) = this.sale_core(b, core, incarnation)
                                        else {
                                            return Some(MarketSellRefusal::ScopeChanged);
                                        };
                                        // A pause since the last render needs fresh consent.
                                        if !warned
                                            && needs_start_warning(b.session.core_run_state(core))
                                        {
                                            return Some(MarketSellRefusal::Stopped);
                                        }
                                        let res = match sale {
                                            Sale::LimitClose => this
                                                .backend
                                                .update(cx, |b, _| limit_close(b, core, &market_c)),
                                            Sale::Close => b
                                                .session
                                                .market_sell_position(core, market_c.clone()),
                                            Sale::Spot(amount) => {
                                                let qty = amount.qty();
                                                // The LIVE quote-denominated price, not the one
                                                // rendered into the row: a wallet-derived row
                                                // prices in USDT, and a confirmation left open
                                                // goes stale against the book it must cross.
                                                let free =
                                                    amount.available(data, &market_c, &coin_c);
                                                if !free.is_finite() || qty > free {
                                                    return Some(
                                                        MarketSellRefusal::InsufficientFree,
                                                    );
                                                }
                                                let price = super::spot_order::live_price(
                                                    b, core, &market_c,
                                                );
                                                let Some(price) = price else {
                                                    return Some(MarketSellRefusal::NoPrice);
                                                };
                                                b.session.market_sell_token(
                                                    core,
                                                    market_c.clone(),
                                                    qty,
                                                    price,
                                                )
                                            }
                                        };
                                        if let Err(err) = res {
                                            log::warn!("assets sale {market_c} failed: {err:#}");
                                            return Some(MarketSellRefusal::NotSent);
                                        }
                                        cx.notify();
                                        None
                                    });
                                    if let Some(refusal) = refusal {
                                        window.push_notification(
                                            MoonNotification::warning(refusal.message()),
                                            cx,
                                        );
                                    }
                                    window.close_dialog(cx);
                                })
                                .render(),
                        ),
                )
        },
    );
}

#[cfg(test)]
mod tests;
