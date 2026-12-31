//! Header-owned faces use the same presentation and popover builders in every row.

mod facts;
pub(super) mod width;

pub(crate) use facts::HeaderInputs;
pub(super) use facts::{Facts, facts};

use gpui::{AnyElement, App, Entity, IntoElement, RenderOnce, Window, div};
use moon_core::config::{WorkspaceMode, presets::sections::bars::controls::*};
use moon_ui::{MoonPalette, MoonPopoverPlacement};
use rust_i18n::t;

use super::{ControlHost, Drawn, PopupAnchor};
use crate::{
    Backend,
    chrome::{
        clock, lite, market_badge, quiet,
        terminal_chrome::{self as header, HeaderPreset, Native, Ticker, update_button},
    },
    design,
    shell::{
        Shell,
        header::{Place, Popup, State},
        lite_popup::{active_name, picker::Room},
    },
};

/// Widths are available to the row while the shell is leased. Construct the actual menus only
/// after it has returned its element tree, and only for the form that survived folding.
#[derive(IntoElement)]
struct Trigger<F: FnOnce(&mut Window, &mut App) -> AnyElement + 'static>(F);

impl<F: FnOnce(&mut Window, &mut App) -> AnyElement + 'static> RenderOnce for Trigger<F> {
    /// GPUI now owns the window and can read the previously leased shell.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        (self.0)(window, cx)
    }
}

/// Only a movable face needs both alternatives. Native fitting compares rounded widths,
/// so keep the full form when shortening could not actually release a pixel.
fn readout(
    [short, full]: [f32; 2],
    expanded: Option<bool>,
    folded: &mut Vec<(f32, AnyElement)>,
    face: impl Fn(bool) -> AnyElement,
) -> (f32, AnyElement) {
    if expanded == Some(false) && short.ceil() < full.ceil() {
        return (short, face(false));
    }
    if expanded.is_none() && short < full {
        folded.push((short, face(false)));
    }
    (full, face(true))
}

/// A visitor has no header stretch, draft identity or native measurements.
pub(super) fn draw(
    control: &str,
    host: &ControlHost<'_>,
    backend: &Entity<Backend>,
    shell: Option<&Entity<Shell>>,
    p: MoonPalette,
    cx: &App,
) -> Option<Drawn> {
    host.header_control(control, backend, shell, None, p, cx)
}

impl ControlHost<'_> {
    /// Tie the real trigger and its lifetime to the same placement as the chosen face.
    fn popup(
        &self,
        kind: Popup,
        anchor: &PopupAnchor,
        shell: Option<&Entity<Shell>>,
        p: MoonPalette,
        render: impl FnOnce(Place, State, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> AnyElement {
        let row = self.row.clone();
        let owner = shell.cloned();
        let anchor = anchor.clone();
        Trigger(move |window: &mut Window, cx: &mut App| {
            let (place, state) = Place::mount(owner, kind, anchor, row, p, window, cx);
            render(place, state, window, cx)
        })
        .into_any_element()
    }

    /// The native row also has passive measurements for exactly this frame, including the draft
    /// preset name. Other rows share the same actions and supply their own width budgets.
    pub(in crate::chrome) fn header_control(
        &self,
        control: &str,
        backend: &Entity<Backend>,
        shell: Option<&Entity<Shell>>,
        native: Option<&Native<'_>>,
        p: MoonPalette,
        cx: &App,
    ) -> Option<Drawn> {
        let b = backend.read(cx);
        let group = self.group;
        let fit = native.and_then(|row| row.fit);
        let anchor = PopupAnchor::for_row(self.key(), fit.is_some(), control);
        let available = native.map_or(f32::INFINITY, |row| row.width);
        let mut folded = Vec::new();
        let (width, body) = match control {
            MODE => {
                let label = match b.workspace_mode(group) {
                    WorkspaceMode::AutoTrading => t!("workspace.mode.auto"),
                    WorkspaceMode::Classic => t!("workspace.mode.classic"),
                }
                .to_string();
                // The native pair is measured together and always uses intrinsic sizing.
                let width = native.map_or_else(|| width::selector(&label, cx), |_| 0.);
                let group = group.to_owned();
                let backend = backend.clone();
                let owner = shell.cloned();
                let body = Trigger(move |window: &mut Window, cx: &mut App| {
                    let Some(shell) = owner else {
                        return header::workspace_pill("header-workspace-mode-pill", label, p, cx)
                            .into_any_element();
                    };
                    let room = shell
                        .read(cx)
                        .workspace_menu_open()
                        .then(|| Room::new(available, window));
                    header::workspace_mode_selector(&group, &backend, shell, room, cx)
                });
                (width, body.into_any_element())
            }
            PRESET => {
                let preset = native
                    .map(|row| row.preset.clone())
                    .unwrap_or_else(|| HeaderPreset {
                        name: active_name(b, group),
                        highlight: b.presets.highlight_picker,
                        draft_private: None,
                    });
                let width = native.map_or_else(|| width::selector(&preset.name, cx), |_| 0.);
                let backend = backend.clone();
                let group = group.to_owned();
                let owner = shell.cloned();
                let body = Trigger(move |window: &mut Window, cx: &mut App| {
                    let picker = if let Some(shell) = owner {
                        let content = shell.update(cx, |s, cx| s.preset_menu(p, window, cx));
                        lite::header_preset_picker(
                            shell,
                            preset.name,
                            preset.highlight,
                            content,
                            available,
                            cx,
                        )
                    } else {
                        lite::preset_trigger(preset.name, preset.highlight, false, available, cx)
                            .into_any_element()
                    };
                    crate::problem_report::covers::preset(
                        &backend,
                        &group,
                        preset.draft_private,
                        picker,
                        cx,
                    )
                    .into_any_element()
                });
                (width, body.into_any_element())
            }
            CORE => {
                let width = native.map_or_else(|| width::core(b, group, cx), |row| row.core);
                let backend = backend.clone();
                let group = group.to_owned();
                let body = self.popup(
                    Popup::Core,
                    &anchor,
                    shell,
                    p,
                    move |place, state, _, cx| {
                        header::core_selector(&group, &backend, place, state.open, available, p, cx)
                    },
                );
                (width, body)
            }
            MARKET => {
                let scoped = b.scoped_trade_core(group);
                let width = native.map_or_else(
                    || market_badge::width(scoped, b, cx),
                    |row| Some(row.needs.market),
                )?;
                if width == 0. {
                    return None;
                }
                let backend = backend.clone();
                let body = self.popup(
                    Popup::Market,
                    &anchor,
                    shell,
                    p,
                    move |place, state, _, cx| {
                        market_badge::market_badge(scoped, &backend, place, state.open, p, cx)
                            .unwrap_or_else(|| div().into_any_element())
                    },
                );
                (width, body)
            }
            TRADE_MODE => {
                let emu = header::scoped_readouts(b, b.scoped_trade_core(group)).1?;
                (
                    fit.map_or_else(|| width::trade_mode(emu, cx), |_| 0.),
                    header::header_trade_mode_tag(Some(emu))?,
                )
            }
            GEAR => {
                let body = if b.core_settings_expert() {
                    let group = group.to_owned();
                    let backend = backend.clone();
                    header::gear_trigger()
                        .on_click(move |_, window, cx| {
                            let display = crate::window::windowing::window_display_id(window, cx);
                            crate::core_expert::open(
                                backend.clone(),
                                Some(window.window_handle()),
                                display,
                                group.clone(),
                                cx,
                            );
                        })
                        .render()
                        .into_any_element()
                } else if shell.is_none() {
                    header::gear_trigger()
                        .disabled(true)
                        .tooltip(t!("toolbar.edit_in_group").to_string())
                        .render()
                        .into_any_element()
                } else {
                    self.popup(Popup::Gear, &anchor, shell, p, move |place, state, _, _| {
                        header::header_gear_popover(
                            "core-gear",
                            MoonPopoverPlacement::BottomStart,
                            crate::shell::core_settings_popup::CONTENT_W,
                            state.content,
                            header::gear_trigger().render(),
                            move |open, window, cx| {
                                place.update(open, cx, |s, cx| {
                                    s.set_core_settings_open(open, window, cx)
                                });
                            },
                        )
                        // The General tab's sound dropdowns use separate deferred layers.
                        .close_on_content_click(false)
                        .overlay_closable(false)
                        .into_any_element()
                    })
                };
                (
                    native.map_or_else(|| design::action_control_h_value(cx), |row| row.needs.gear),
                    body,
                )
            }
            BALANCE => {
                let balance = header::scoped_readouts(b, b.scoped_trade_core(group)).0;
                let [free, total] =
                    native.map_or_else(|| width::balance(balance, cx), |row| row.needs.balance);
                let face = |show_total| {
                    header::balance_trigger(
                        group.to_owned(),
                        backend.clone(),
                        balance,
                        show_total,
                        p,
                        cx,
                    )
                    .into_any_element()
                };
                readout([free, total], fit.map(|f| f.total), &mut folded, face)
            }
            STRATEGY => {
                let minimum = match native {
                    Some(row) if row.needs.manual > 0. => row.needs.manual,
                    Some(_) => return None,
                    None => b.manual_strategy_width(group, cx)?,
                };
                let room = native.and_then(|row| row.room);
                let make = |room| {
                    let group = group.to_owned();
                    let backend = backend.clone();
                    self.popup(
                        Popup::Strategy,
                        &anchor,
                        shell,
                        p,
                        move |place, state, window, cx| {
                            let Some((element, visible)) =
                                crate::controls::manual_strategy_controls(
                                    &group, &backend, &place, state.menu, state.open, room, p, cx,
                                )
                            else {
                                return div().into_any_element();
                            };
                            if !visible && (state.open || state.menu.is_some()) {
                                place.retire(window, cx);
                            }
                            element
                        },
                    )
                };
                let visitor;
                let rooms = match native {
                    Some(row) => &row.strategy_rooms,
                    None => {
                        visitor = b.manual_strategy_rooms(group, minimum, cx);
                        &visitor
                    }
                };
                if let Some((&full, shorter)) = rooms.split_first() {
                    folded.extend(shorter.iter().map(|&w| (w, make(Some(w)))));
                    folded.push((minimum, make(None)));
                    (full, make(Some(full)))
                } else {
                    (minimum, make(room))
                }
            }
            UPDATE => {
                let cluster = update_button::update_cluster(backend, &b.updater, p, cx, available)?;
                let width =
                    native.map_or_else(|| design::action_control_h_value(cx), |row| row.update);
                (width, cluster.into_any_element())
            }
            "header.ticker" => {
                let selected = native.map_or_else(|| b.header_ticker(), |row| row.selected.clone());
                let ticker = native.map_or_else(
                    || Ticker::read(selected.as_ref(), b),
                    |row| row.ticker.clone(),
                );
                let [short, full] =
                    native.map_or_else(|| width::ticker(&ticker, cx), |row| row.needs.ticker);
                let face = |deltas| {
                    let group = group.to_owned();
                    let selected = selected.clone();
                    let backend = backend.clone();
                    let row = header::ticker_readout(&ticker, deltas, p, cx);
                    self.popup(Popup::Ticker, &anchor, shell, p, move |place, _, _, _| {
                        header::ticker_trigger(group, selected, row, &backend, place)
                            .into_any_element()
                    })
                };
                readout([short, full], fit.map(|f| f.deltas), &mut folded, face)
            }
            "header.quiet" => {
                let backend = backend.clone();
                let body = self.popup(
                    Popup::Quiet,
                    &anchor,
                    shell,
                    p,
                    move |place, state, _, cx| {
                        quiet::header_quiet_cluster(&backend, place, state.content, p, cx)
                    },
                );
                (quiet::header_quiet_width(cx), body)
            }
            "header.clock" => (
                native.map_or_else(
                    || clock::header_clock_width(backend, cx),
                    |row| row.needs.clock,
                ),
                clock::header_clock(backend, p, cx),
            ),
            _ => return None,
        };
        Some(Drawn {
            narrow_menu: None,
            width,
            body,
            folded,
            anchor,
        })
    }
}
