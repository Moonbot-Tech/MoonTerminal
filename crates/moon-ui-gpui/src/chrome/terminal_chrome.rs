//! Terminal-specific chrome composition over MoonPalette primitives.
//!
//! This is an adapter layer, not a reusable MoonPalette control: it knows about
//! Backend actions and MoonTerminal header content, while generic visuals still
//! come from MoonPalette tokens/components.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonSize, MoonButtonVariant, MoonMenuItem, MoonPalette,
    MoonPopover, MoonPopoverPlacement, MoonPopupMenu, MoonRect, MoonSelectorPill,
    MoonSelectorSegment, MoonSize, MoonTag, MoonWindowFrame, h_flex,
};
use rust_i18n::t;

use moon_core::config::WorkspaceMode;
use moon_core::config::presets::sections::bars::BarId;
use moon_core::feed::ConnStatus;
use moon_core::session::BalanceState;
use moon_core::util::fmt;

use crate::chrome::controls::{self as placements, ControlHost, Drawn};
use crate::chrome::lite::{LiteControl, LiteView};
use crate::shell::{Shell, header::Place, lite_popup::picker::Room};
use crate::{Backend, design};

mod fit;
mod header_row;
mod ordered;
pub(super) mod update_button;

pub(super) use fit::fixed_faces;
pub(crate) use fit::{HeaderFit, HeaderNeeds, ScaleProbe};
pub(super) use header_row::HeaderRow;

/// The header gear's trigger, built once for both faces it can open.
///
/// The two branches that use it are structurally different — one is a `MoonPopover`'s trigger, the
/// other a plain button — but the button itself must be the SAME: an icon that changed with the
/// preference would read as a different control rather than the same one behaving differently. The
/// tooltip names the thing it opens (core settings), not the face it opens it in — that stays
/// right whichever branch is live.
pub(super) fn gear_trigger() -> MoonButton {
    MoonButton::new("core-gear")
        .leading_icon(MoonButtonIconSlot::new("icons/settings-2.svg"))
        .variant(MoonButtonVariant::Panel)
        .tooltip(t!("core_settings.title").to_string())
}

/// The picker can display a different identity from the installed preset during editing.
#[derive(Clone, PartialEq)]
pub(crate) struct HeaderPreset {
    pub name: String,
    pub highlight: bool,
    /// A draft knows its own provenance. The installed picker resolves it only for captures.
    pub draft_private: Option<bool>,
}

/// Context owned by the header region. It can be measured eagerly or on a cached-view miss.
pub(crate) struct Header<'a> {
    pub group: &'a str,
    pub backend: &'a Entity<Backend>,
    pub updater: &'a Entity<crate::update::UpdateController>,
    pub shell: Entity<Shell>,
    pub size_edit: Option<&'a crate::controls::toolbar::PresetCell>,
    pub size_origins: std::collections::HashMap<String, Entity<std::cell::Cell<usize>>>,
    pub selected: Option<(u64, String)>,
    pub preset: HeaderPreset,
    pub lite: &'a LiteView,
    /// A shortcut could not find a mounted gear in any row of this window.
    pub pin_gear: bool,
    pub strat_room: Option<f32>,
    pub width: f32,
}

/// Passive samples and the corresponding data for the native header's mounted faces.
pub(super) struct Native<'a> {
    pub width: f32,
    pub preset: &'a HeaderPreset,
    pub selected: &'a Option<(u64, String)>,
    pub ticker: &'a Ticker,
    pub needs: HeaderNeeds,
    pub edited: bool,
    pub strategy_rooms: Vec<f32>,
    pub core: f32,
    pub update: f32,
    pub room: Option<f32>,
}

/// Keep both in-flow drag handles and the window frame outside the list. A row without an
/// explicit edit uses its original width ladder and divider rhythm.
pub fn header(
    request: Header<'_>,
    p: MoonPalette,
    window: &mut Window,
    cx: &mut App,
) -> (AnyElement, HeaderNeeds, usize) {
    let Header {
        group,
        backend,
        updater,
        ref shell,
        size_edit: _,
        size_origins: _,
        ref selected,
        ref preset,
        lite,
        pin_gear,
        strat_room,
        width,
    } = request;
    let b = backend.read(cx);
    let (overview, scoped_core) = header_scope(b, group);
    let (balance, trade_emu) = scoped_readouts(b, scoped_core);
    let account = (!overview).then_some(balance);
    let manual = b.manual_strategy_width(group, cx).unwrap_or_default();
    let edited = pin_gear || !lite.is_native(&BarId::Header);
    let strategy_rooms = if edited && manual > 0. {
        b.manual_strategy_rooms(group, manual, cx)
    } else {
        Vec::new()
    };
    let ticker = Ticker::read(selected.as_ref(), b);
    let mode = b.workspace_mode(group);
    let market = crate::chrome::market_badge::badge_face(scoped_core, b, cx);
    let state = updater.read(cx).state();
    let core = CoreSelector::read(b, group, p).face;
    let fixed = fixed_faces(
        (mode_label(mode), preset.name.clone()),
        core.render(width, p, cx),
        trade_emu,
        &state,
        width,
        cx,
    );
    let clock = crate::chrome::clock::header_clock_width(backend, cx);
    let mut needs = HeaderNeeds::measure(fixed, market, account, &ticker, clock, window, cx);
    needs.manual = manual;
    let mut native = Native {
        width,
        preset,
        selected,
        ticker: &ticker,
        needs,
        edited,
        strategy_rooms,
        core: 0.,
        update: 0.,
        room: (!edited).then_some(strat_room).flatten(),
    };
    // These have a combined width on the original row. A moved or doubled core needs its own.
    if edited {
        let core = core.render(width, p, cx);
        native.core = fit::natural_width("measure-core", core, window, cx);
        if let Some(label) = update_button::update_button_label(&state) {
            let sample =
                update_button::cluster(label, &state, String::new(), p, cx, width, |_, _, _| {});
            native.update = fit::natural_width("measure-update", sample, window, cx);
        }
    }
    let ordered::Controls {
        selectors,
        trading,
        manual,
        update,
        ambient,
        continuation,
        fit,
    } = ordered::compose(&request, &native, p, window, cx);
    if !edited && fit.ticker {
        needs.ticker_corner = Some(fit.ticker_corner(width, clock, cx));
    }
    let edit_frame = crate::shell::editor::gate::frame(backend.read(cx), window);
    let brand = header_brand(
        MoonWindowFrame::main("terminal-header-brand-drag", 0.0).drag_handle(),
        fit.wordmark,
        p,
        cx,
    );
    let spacer = crate::shell::editor::gate::mark(
        MoonWindowFrame::main("terminal-header-spacer-drag", 0.0)
            .drag_handle()
            .h_full()
            .flex_1()
            .min_w_0()
            .flex(),
        &edit_frame,
    );
    let room_shell = shell.clone();
    let room = if edited {
        h_flex().flex_1().min_w_0().h_full().child(spacer)
    } else {
        strategy_stretch(&needs, &fit).child(strat_room_row(
            manual,
            spacer,
            move |room, window, cx| {
                if room_shell.update(cx, |shell, _| shell.set_header_strat_room(room)) {
                    let shell = room_shell.clone();
                    window.on_next_frame(move |_, cx| shell.update(cx, |_, cx| cx.notify()));
                }
            },
            cx,
        ))
    };
    let base = h_flex()
        .w_full()
        // The native frame controls must retain one full row even in stacked mode.
        .h(design::header_height_px(cx))
        .flex_none();
    let row = HeaderRow {
        brand: crate::shell::editor::gate::mark(
            brand.debug_selector(|| "edit-title".into()),
            &edit_frame,
        )
        .into_any_element(),
        edit_frame,
        selectors,
        trading,
        room,
        update,
        ambient,
    }
    .render(base, fit.stacked, p, cx);
    let lines = if fit.stacked { 2 } else { 1 } + continuation.len();
    let row = if continuation.is_empty() {
        row
    } else {
        moon_ui::v_flex()
            .flex_none()
            .w_full()
            .child(row)
            .children(continuation)
            .into_any_element()
    };
    #[cfg(test)]
    let row = super::tests::record::header(row);
    (row, needs, lines)
}

/// Keep a drag handle even where only the plane fits.
pub(super) fn header_brand(handle: Div, wordmark: bool, p: MoonPalette, cx: &App) -> Div {
    handle
        .flex()
        .items_center()
        .gap(design::ui_px(cx, design::CHROME_GAP))
        .map(|cluster| {
            if wordmark {
                cluster.child(design::header_logo(cx))
            } else {
                cluster.child(design::header_mark(cx))
            }
        })
        .child(design::chrome_divider(cx, p))
        .flex_none()
        .h_full()
}

/// The balance figure and the emulator/real flag of the header's scoped core.
///
/// The caller supplies the core after resolving Overview and the window's scope.
///
/// Returns:
///     The balance only when the store classifies it as usable, and the trade mode only when a
///     settings snapshot exists — `None` must not render as Real.
pub(super) fn scoped_readouts(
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

/// Protect the strategy floor in layout too. Rounding the two edges of the flex space
/// separately can otherwise take a fraction of a pixel back from the reserved width.
pub(super) fn strategy_stretch(needs: &HeaderNeeds, fit: &HeaderFit) -> Div {
    h_flex()
        .flex_1()
        .min_w(px(if fit.manual { needs.manual } else { 0. }))
        .overflow_x_hidden()
        .h_full()
}

/// The manual-strategy cluster and the drag spacer share the remaining header width.
///
/// Every other section of the header row is rigid (`flex_none`), so this `flex_1` box is laid out
/// at exactly what they leave — a width that does not depend on its own content: a zero flex basis
/// and a minimum set only by the toggle and picker, with a shrinkable holder so an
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
    #[cfg(test)]
    let tag = super::tests::record::trade_mode(tag);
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

/// Keep the group and the backend authority paired for the lifetime of the picker.
pub(super) fn workspace_mode_selector(
    group: &str,
    backend: &Entity<Backend>,
    shell: Entity<Shell>,
    open_room: Option<Room>,
    cx: &App,
) -> AnyElement {
    let mode = backend.read(cx).workspace_mode(group);
    let backend = backend.clone();
    let group = group.to_owned();
    workspace_mode_picker(
        mode,
        open_room,
        move |open, cx| {
            shell.update(cx, |shell, cx| {
                shell.set_header_workspace_mode_open(open, cx)
            })
        },
        move |mode, cx| {
            backend.update(cx, |backend, backend_cx| {
                backend.set_workspace_mode(&group, mode, backend_cx);
            });
        },
        cx,
    )
}

/// Fit both columns independently. A long translation may need one or two steps
/// below the preset size to stay on one line. Narrow windows wrap at that size.
fn mode_columns(rows: [(&str, &str); 2], cx: &App) -> (f32, f32, Pixels) {
    use crate::shell::lite_popup::picker;
    let limit = picker::content_limit(f32::INFINITY, cx);
    let measure = |step: f32| {
        let names = picker::names_width(rows.map(|(name, _)| name), step, cx).ceil();
        let descriptions = rows.into_iter().fold(0_f32, |widest, (_, text)| {
            let size = design::BODY_TEXT + step;
            widest.max(
                design::ui_text_width_zoomed(cx, text, size, FontWeight::NORMAL.0, false).ceil(),
            )
        });
        (
            names,
            picker::measured_width(names, descriptions, cx),
            design::t_body_step_px(cx, step),
        )
    };
    for step in [design::BODY_LG_STEP, 0.] {
        let columns = measure(step);
        if columns.1 < limit {
            return columns;
        }
    }
    measure(-1.)
}

/// Keep the controlled host mounted on close so MoonUI can restore the previous focus.
/// Only the open picker needs to translate and lay out its descriptions.
fn workspace_mode_picker(
    mode: WorkspaceMode,
    open_room: Option<Room>,
    set_open: impl Fn(bool, &mut App) + Clone + 'static,
    select: impl Fn(WorkspaceMode, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    use crate::shell::lite_popup::picker;

    let p = MoonPalette::active(cx);
    let auto = mode == WorkspaceMode::AutoTrading;
    let auto_label = t!("workspace.mode.auto").to_string();
    let manual_label = t!("workspace.mode.classic").to_string();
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
    let pill = workspace_pill("header-workspace-mode-pill", label, p, cx);
    let toggle = set_open.clone();
    let mut popup = MoonPopover::new("header-workspace-mode")
        .placement(MoonPopoverPlacement::BottomStart)
        .chrome(moon_ui::MoonPopoverChrome::Picker)
        .fit_content()
        .open(open_room.is_some())
        .on_open_change(move |open, _, cx| toggle(open, cx))
        .trigger(pill);
    if let Some(room) = open_room {
        let rows = [
            (
                WorkspaceMode::AutoTrading,
                "header-workspace-mode-auto",
                auto_label,
                t!("workspace.mode.auto_description").to_string(),
            ),
            (
                WorkspaceMode::Classic,
                "header-workspace-mode-manual",
                manual_label,
                t!("workspace.mode.classic_description").to_string(),
            ),
        ];
        let (name_width, natural, text_size) = mode_columns(
            rows.each_ref()
                .map(|(_, _, name, description)| (name.as_str(), description.as_str())),
            cx,
        );
        let available = picker::content_limit(room.width, cx);
        let columns = Room {
            width: available,
            ..room
        };
        let width = natural.min(available);
        let mut group = picker::group(p, cx);
        for (index, (choice, id, name, description)) in rows.into_iter().enumerate() {
            let switch = select.clone();
            let close = set_open.clone();
            group = group.child(picker::entry(
                picker::Choice {
                    index,
                    radio_id: id.into(),
                    name,
                    description,
                    active: mode == choice,
                    blocked: false,
                    first: index == 0,
                    text_size,
                    name_width: picker::name_column(columns, name_width, cx),
                    actions_below: false,
                },
                move |_, cx| {
                    switch(choice, cx);
                    close(false, cx);
                },
                cx,
            ));
        }
        popup = popup.content(
            picker::body(cx)
                .font_family(design::ui_font())
                .w(px(width))
                .child(picker::heading(
                    t!("workspace.mode.title").to_string(),
                    "header-workspace-mode-close",
                    move |_, _, cx| set_open(false, cx),
                    p,
                    cx,
                ))
                .child(group),
        );
    }
    div()
        .id("header-workspace-mode-tip")
        .tooltip(crate::panels::common::text_tooltip(tooltip))
        .child(popup)
        .into_any_element()
}

/// The selected quote is read once so a feed tick cannot change its width after fitting.
#[derive(Clone, PartialEq)]
pub(super) struct Ticker {
    pub(super) base: String,
    /// The currency the price is in, empty while the market's label is unknown.
    pub(super) currency: String,
    pub(super) quote: Option<moon_core::market::MarketTickerReadout>,
}

impl Ticker {
    /// Resolve the selected pair or the placeholder shown before the first tick.
    pub(super) fn read(sel: Option<&(moon_core::session::CoreId, String)>, b: &Backend) -> Self {
        let source = b.session.market_source();
        let (base, currency) = sel.map_or_else(
            || ("BTC".to_owned(), String::new()),
            |(core, market)| {
                let label = source.market_label(*core, market);
                (label.coin, label.quote)
            },
        );
        let quote = sel.and_then(|(core, market)| source.market_ticker(*core, market));
        #[cfg(test)]
        let quote = TEST_QUOTE
            .get()
            .map(|last| moon_core::market::MarketTickerReadout {
                last,
                ..Default::default()
            })
            .or(quote);
        Self {
            base,
            currency,
            quote,
        }
    }
}

pub(super) const TICKER_GAP: f32 = 10.;
pub(super) const DELTA_GAP: f32 = 3.;

/// Draw the full or price-only face from the same data used to budget it.
pub(super) fn ticker_readout(
    ticker: &Ticker,
    show_deltas: bool,
    p: MoonPalette,
    cx: &App,
) -> Stateful<Div> {
    let base = &ticker.base;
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
            .gap(design::ui_px(cx, DELTA_GAP))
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
        .debug_selector(|| "header-ticker".into())
        .flex_none()
        .items_center()
        // Wider than the U+0020 inside a grouped price ("61 333"): with a narrower gap the eye
        // binds "333$" to the next token and reads the thousands group as a separate number.
        .gap(design::ui_px(cx, TICKER_GAP))
        .font_family(design::mono())
        .text_size(design::t_body(cx))
        .cursor_pointer()
        .child(
            div()
                .text_color(rgb(p.text_soft))
                .child(format!("1 {base} =")),
        );
    match ticker.quote {
        Some(t) => {
            row = row
                .child(
                    div()
                        .text_color(rgb(p.text))
                        .font_weight(FontWeight::SEMIBOLD)
                        .debug_selector(move || format!("header-quote:{}", t.last))
                        .child(ticker_price(t.last, &ticker.currency)),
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
    row
}

/// Single-click opens the chart, double-click picks a rate source.
pub(super) fn ticker_trigger(
    group: String,
    sel: Option<(moon_core::session::CoreId, String)>,
    row: Stateful<Div>,
    backend: &Entity<Backend>,
    shell: Place,
) -> impl IntoElement {
    let backend = backend.clone();
    let detached = shell.disabled();
    row.when(detached && sel.is_none(), |row| {
        row.opacity(0.5).cursor(CursorStyle::Arrow)
    })
    .tooltip(move |window, cx| {
        let tip = if detached {
            t!("toolbar.edit_in_group")
        } else {
            t!("header.ticker_tip")
        };
        crate::panels::common::text_tooltip(tip.to_string())(window, cx)
    })
    // A single click opens the ticker coin's chart on Main, matching ticker clicks in Orders and
    // Assets; a double-click opens the coin/core picker. The first click of a double-click may
    // already queue a chart request, but it does not raise the window because `activate` is false.
    .on_click(move |ev: &ClickEvent, window, cx| {
        if ev.click_count() >= 2 {
            shell.update(true, cx, |s, cx| s.toggle_ticker_popup(window, cx));
            return;
        }
        let Some((core, market)) = sel.clone() else {
            // An unresolved source has no core or market to open, so show the picker instead.
            shell.update(true, cx, |s, cx| s.toggle_ticker_popup(window, cx));
            return;
        };
        backend.update(cx, |b, bcx| {
            if b.open_on_main_if_authorized(Some(&group), (core, market), false) {
                bcx.notify();
            }
        });
    })
}

/// The ticker price with every digit that tells it from another price, and its currency.
///
/// The dollar sign stands only for a dollar quote. Any other market names its currency, and an
/// unknown one is left out rather than guessed.
pub(super) fn ticker_price(price: f64, currency: &str) -> String {
    let price = fmt::group_decimal(&fmt::adaptive(price));
    if moon_core::symbol::is_usd_stable(currency) {
        format!("{price}$")
    } else if currency.is_empty() {
        price
    } else {
        format!("{price} {currency}")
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
    let (label, label_w) = design::fit_text_middle(text, max_label_w, measure);
    (label, (label_w + chrome_w).ceil())
}

/// Share space between the two unbounded names. At the compact header width, reserve the
/// brand, mode, trading status, dividers and frame controls before fitting either label.
pub(super) fn header_label_cap(width: f32, max: f32, cx: &App) -> f32 {
    let extra = width - design::COMPACT_HEADER_W;
    (design::ui_value(cx, 36.) + extra * 0.22)
        .max(design::ui_value(cx, 16.))
        .min(design::font_w(cx, max))
}

/// The pill and every host reserve the same width even for a long core name.
pub(super) fn core_geometry(raw_active_name: &str, chrome_width: f32, cx: &App) -> (String, f32) {
    // Chrome outside the label: left/right padding, status dot, gap, and borders. The absolute
    // caret occupies the right-padding reservation instead of adding another flex child.
    let label_cap = header_label_cap(chrome_width, design::HEADER_LABEL_MAX_W, cx);
    let chrome_w = design::ui_value(cx, 44.0);
    let (active_name, measured_w) =
        fit_header_core_trigger(raw_active_name, label_cap, chrome_w, |text| {
            design::ui_text_width_zoomed(cx, text, design::BODY_TEXT, 500.0, true)
        });
    // The middle cut keeps the last eight characters even when they are wider than the cap.
    // Layout stays inside the cap; the clip hides the extra instead of pushing the next control.
    let trigger_w = measured_w.min((label_cap + chrome_w).ceil());
    (active_name, trigger_w)
}

/// Render the measured core pill independently of the menu's session data.
pub(super) fn header_core_pill(
    raw_active_name: &str,
    dot_color: u32,
    auto: bool,
    chrome_width: f32,
    p: MoonPalette,
    cx: &App,
) -> Div {
    let (active_name, trigger_w) = core_geometry(raw_active_name, chrome_width, cx);
    let trigger_h = design::action_control_h_value(cx);
    // `MoonSelectorPill` takes `height` and `radius` in DESIGN units and scales them by
    // `tokens.ui()` itself, while `bounds` takes final pixels. `trigger_h` is already scaled, so
    // undo that once here and feed the design-unit value to the two that will be scaled again —
    // otherwise the radius is scaled twice and the pill stops being a stadium at any `ui_scale`
    // other than the default 1.0, where the double multiply is invisible.
    let trigger_h_units = trigger_h / design::ui_value(cx, 1.0);
    // Same glyph and size as the workspace pills (`workspace_pill`). MoonUI's own caret is 8px
    // and pinned 5px from the top, so it sits high and thin beside those controls. The pill's
    // right pad (23) already reserves the caret's slot; center this glyph in that pad.
    let caret_size = MoonButtonSize::tier_icon_size(MoonSize::Xs);
    let caret_inset = (23.0 - caret_size) / 2.0;
    let caret_top = (trigger_h - design::ui_value(cx, caret_size)) / 2.0;
    let mut pill = div()
        .debug_selector(|| "core".into())
        .relative()
        .flex_none()
        .overflow_hidden()
        .w(px(trigger_w))
        .h(px(trigger_h))
        .child(
            MoonSelectorPill::new("header-core-pill")
                .bounds(MoonRect::new(0.0, 0.0, trigger_w, trigger_h))
                .height(trigger_h_units)
                .radius(trigger_h_units / 2.0)
                .leading_dot(dot_color)
                .disabled(auto)
                .caret(false)
                .segment(
                    MoonSelectorSegment::new(active_name)
                        .color(p.text)
                        .weight(500.0)
                        .font_size(design::body_font_base(cx, 0.0)),
                )
                .render(),
        );
    if !auto {
        pill = pill.child(
            div()
                .absolute()
                .right(design::ui_px(cx, caret_inset))
                .top(px(caret_top))
                .child(
                    moon_ui::MoonDisclosure::glyph(false)
                        .direction(moon_ui::MoonDisclosureDirection::DownUp)
                        .size(caret_size),
                ),
        );
    }
    pill
}

/// The trade badge and gear describe a single account only outside Overview.
fn header_scope(b: &Backend, group: &str) -> (bool, Option<moon_core::session::CoreId>) {
    (b.is_auto_overview_scope(group), b.scoped_trade_core(group))
}

/// Label shared by both intrinsic measurements of the workspace selector.
fn mode_label(mode: WorkspaceMode) -> String {
    match mode {
        WorkspaceMode::AutoTrading => t!("workspace.mode.auto"),
        WorkspaceMode::Classic => t!("workspace.mode.classic"),
    }
    .to_string()
}

/// Resolve the core list once. Candidate widths only re-fit the visible label.
struct CoreSelector {
    cores: Vec<(moon_core::session::CoreId, String)>,
    active: Option<moon_core::session::CoreId>,
    face: CoreFace,
}

/// Keep only the visible choice for layout, never the entire menu.
#[derive(PartialEq)]
struct CoreFace {
    placeholder: bool,
    auto: bool,
    name: String,
    dot: u32,
}

impl CoreSelector {
    /// Resolve scope, membership and status together before measuring any faces.
    fn read(b: &Backend, group: &str, p: MoonPalette) -> Self {
        // The label and menu must agree on membership. Other group_cores callers
        // establish that membership and still need the complete list.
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
        let active_ready = active
            .and_then(|id| b.session.store().core(id))
            .is_some_and(|c| c.status == ConnStatus::Ready);
        let dot_color = if auto && active.is_none() {
            p.accent
        } else if active_ready {
            design::positive_color(p)
        } else {
            design::danger_color(p)
        };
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

        Self {
            face: CoreFace {
                placeholder: cores.is_empty() && !auto,
                auto,
                name: raw_active_name,
                dot: dot_color,
            },
            cores,
            active,
        }
    }
}

impl CoreFace {
    /// Fit the placeholder or pill exactly as it appears at this viewport width.
    fn render(&self, chrome_width: f32, p: MoonPalette, cx: &App) -> AnyElement {
        if self.placeholder {
            MoonTag::new()
                .outline()
                .rounded_full()
                .child(design::status_dot(p.text_muted, cx))
                .label(
                    design::fit_text(
                        &t!("header.no_cores"),
                        header_label_cap(chrome_width, design::HEADER_LABEL_MAX_W, cx),
                        |text| {
                            design::ui_text_width_zoomed(cx, text, design::BODY_TEXT, 500., false)
                        },
                    )
                    .0,
                )
                .into_any_element()
        } else {
            header_core_pill(&self.name, self.dot, self.auto, chrome_width, p, cx)
                .into_any_element()
        }
    }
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
/// group has no cores, paired with a passive copy for intrinsic width measurement.
pub(super) fn core_selector(
    group: &str,
    backend: &Entity<Backend>,
    shell: Place,
    open: bool,
    chrome_width: f32,
    p: MoonPalette,
    cx: &App,
) -> (AnyElement, AnyElement) {
    let b = backend.read(cx);
    let choice = CoreSelector::read(b, group, p);
    let face = || choice.face.render(chrome_width, p, cx);
    if choice.face.placeholder {
        return (face(), face());
    }
    let active = choice.active;
    let auto = choice.face.auto;
    let cores = &choice.cores;
    // The header renders continuously, but exchange discovery scans every client snapshot. Build
    // the hidden menu only after controlled open state triggers a repaint.
    let items = if open && !auto {
        let venues = b.session.core_venues();
        let sections = crate::controls::core_menu_sections(cores, venues);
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
                            item_shell.update(false, cx, |shell, cx| {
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
    let pill = match active {
        Some(id) => crate::problem_report::covers::covered_name(
            crate::problem_report::covers::Alias::Core(id),
            face(),
        ),
        None => face(),
    };
    let sample = face();
    if auto {
        return (pill.into_any_element(), sample);
    }

    if shell.disabled() {
        let passive = div()
            .id("header-core-detached")
            .flex_none()
            .opacity(0.5)
            .tooltip(crate::panels::common::text_tooltip(
                choice.face.name.clone(),
            ))
            .child(pill);
        return (passive.into_any_element(), sample);
    }
    let picker = MoonPopover::new("header-core-selector")
        .placement(MoonPopoverPlacement::BottomStart)
        .fit_content()
        .open(open)
        .on_open_change(move |open, _, cx| {
            shell.update(open, cx, |shell, cx| {
                shell.set_header_core_selector_open(open, cx);
            });
        })
        .trigger(
            // MoonSelectorPill::bounds is absolute. This explicit in-flow box therefore owns the
            // exact geometry MoonPopover measures and keeps BottomStart anchored to its left edge.
            pill,
        )
        .content(crate::problem_report::covers::guarded_layer(
            MoonPopupMenu::new("header-core-menu")
                .fit_width(180.0, 560.0)
                .size(MoonSize::Xs)
                .max_height_ui(520.0)
                .items(items)
                .render(),
        ))
        .into_any_element();
    (picker, sample)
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
///     content: Present exactly while the popup is open.
///     trigger: The button that opens it — the header core gear keeps its own Action-sized button,
///         while the quiet-mode gear reuses the panels' shared `popup_gear_trigger`.
///     on_open_change: Handler that records the requested open state on Shell.
///
/// Returns:
///     The given trigger with its popover attached.
pub(crate) fn header_gear_popover(
    id: &'static str,
    placement: MoonPopoverPlacement,
    content_width: f32,
    content: Option<AnyElement>,
    trigger: impl IntoElement,
    on_open_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> MoonPopover {
    MoonPopover::new(SharedString::from(format!("{id}-popover")))
        .placement(placement)
        .content_width_font(content_width)
        .open(content.is_some())
        .on_open_change(on_open_change)
        .trigger(trigger)
        .content(crate::problem_report::covers::guarded_layer(
            content.unwrap_or_else(|| div().into_any_element()),
        ))
}

/// Header balance.
///
/// The caller supplies `Some` only for states with a usable value. `None` therefore represents
/// no core, no snapshot, or no valid valuation and renders as a dash. A `Stale` figure is shown
/// muted and tagged so a retained pre-outage number is not presented as current. Usable figures
/// render in `free / total USDT` order with the shared grouped amount format.
///
/// `show_total` is false on a window too narrow for the " / total USDT" tail.
/// The row then keeps the free amount alone and the
/// tooltip leads with the full line, so the total is hidden from the row but never lost.
///
/// Double-click reveals Assets: Auto requests the existing group-owned surface, Classic opens the
/// singleton window. A dash is still clickable so a first-time user with no snapshot yet can reach
/// the same panel.
pub(super) fn balance_trigger(
    group: String,
    backend: Entity<Backend>,
    balance: Option<(BalanceState, f64, f64)>,
    show_total: bool,
    p: MoonPalette,
    cx: &App,
) -> impl IntoElement {
    balance_label(balance, show_total, p, cx).on_click(move |ev: &ClickEvent, window, cx| {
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
}

/// Share formatted amounts between the label and its compact tooltip.
struct BalanceText {
    amounts: Option<(bool, String, String)>,
    tooltip: String,
}

/// A compact label retains both figures and the freshness marker on hover.
fn balance_text(balance: Option<(BalanceState, f64, f64)>, show_total: bool) -> BalanceText {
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
    BalanceText { amounts, tooltip }
}

/// Both natural widths and the displayed amount use the same formatting and freshness tag.
pub(super) fn balance_label(
    balance: Option<(BalanceState, f64, f64)>,
    show_total: bool,
    p: MoonPalette,
    cx: &App,
) -> Stateful<Div> {
    let BalanceText { amounts, tooltip } = balance_text(balance, show_total);
    let row = h_flex()
        .id("header-balance")
        .flex_none()
        .gap(px(0.0))
        .font_family(design::mono())
        .text_size(design::t_body(cx))
        .text_color(rgb(p.text_soft))
        .cursor_pointer()
        .tooltip(crate::panels::common::text_tooltip(tooltip))
        .child("Balance: ");
    let Some((live, free_text, total_text)) = amounts else {
        return row.child(div().text_color(rgb(p.text_muted)).child("—"));
    };
    row.child(
        div()
            .text_color(rgb(if live { p.text } else { p.text_muted }))
            .font_weight(FontWeight::SEMIBOLD)
            .child(crate::problem_report::covers::covered_sum(free_text)),
    )
    .when(show_total, |el| {
        el.child(
            div()
                .text_color(rgb(p.text_muted))
                .child(crate::problem_report::covers::covered_sum(total_text)),
        )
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
#[cfg(test)]
pub(crate) use tests::TEST_QUOTE;
