//! A placement describes where a control lives. Its original owner still draws it and
//! handles its actions. No row may substitute a trading target for a missing chart.

mod anchor;
mod chart;
mod header;
mod overflow;
mod own;
mod panels;
pub(crate) mod refresh;
mod trading;
mod visitors;

#[cfg(test)]
pub(crate) mod tests;

use std::{cell::OnceCell, rc::Rc};

use gpui::{AnyElement, AnyWindowHandle, App, Entity, SharedString};
use moon_core::config::{
    ChartBucket,
    presets::{
        edit::spare::{self, Reason, WindowFacts},
        sections::bars::{BarId, Item, controls},
    },
};
use moon_ui::MoonPalette;

use crate::{
    Backend,
    chart_tabs::active::{ActiveChart, ControlTargets, Strip, control_targets},
    shell::Shell,
};
pub(crate) use anchor::{ObserveBounds, PopupAnchor};
pub(crate) use header::HeaderInputs;
pub(crate) use overflow::{launcher_menu, more_button, overflow};
pub(crate) use own::editor_command;

/// Only one copy of each required control is protected from overflow. Reserve the longest
/// strip, breaking ties in favour of the later copy, independently of the selected slot.
pub(crate) fn reserved_index<'a>(
    key: &str,
    entries: impl Iterator<Item = (&'a str, Option<usize>)>,
) -> Option<usize> {
    entries
        .enumerate()
        .filter(|(_, (candidate, _))| *candidate == key)
        .max_by_key(|(_, (_, count))| *count)
        .map(|(index, _)| index)
}

/// A strip remains a destination for settings even while its Main is empty.
/// Actions on a market must recheck the pane, core and coin at acceptance.
#[derive(Clone)]
pub(crate) struct ChartTarget {
    pub strip: Strip,
    pub host: String,
    pub tab: (u32, ChartBucket),
    pub pane: Option<ActiveChart>,
}

/// Borrow a row item for construction only. Each repeated strip supplies its own instance name,
/// even though the shared list gives every such strip the same placement ids.
pub(crate) struct ControlHost<'a> {
    pub window: AnyWindowHandle,
    pub group: &'a str,
    pub row: &'a BarId,
    pub host: &'a str,
    pub place: &'a str,
    pub count: Option<usize>,
    /// Supplied by the native strip or resolved by `draw` for a chart control in another row.
    pub tab: Option<ChartTarget>,
}

impl ControlHost<'_> {
    /// Scope both folds and popovers by the instance that actually painted this placement.
    pub(crate) fn key(&self) -> SharedString {
        format!(
            "bar:{}:{}:{}:{}",
            self.window.window_id().as_u64(),
            self.host.len(),
            self.host,
            self.place
        )
        .into()
    }
}

/// A row chooses a face before mounting. Neither measurement nor an unmounted face can
/// populate the popup anchor. Widths are rendered pixels, including any control padding.
pub(crate) struct Drawn {
    pub width: f32,
    pub body: AnyElement,
    /// Alternatives after the full body, from the next widest to the smallest.
    pub folded: Vec<(f32, AnyElement)>,
    pub anchor: PopupAnchor,
    /// Only consulted in a popup narrower than the smallest single-line form.
    pub narrow_menu: Option<Box<dyn FnOnce(f32) -> AnyElement>>,
}

impl Drawn {
    /// An independent width probe must use the same compact forms as the mounted control.
    pub(crate) fn minimum_width(&self) -> f32 {
        self.folded
            .iter()
            .fold(self.width.ceil(), |width, (w, _)| width.min(w.ceil()))
    }

    /// Rows with one compact alternative can keep a binary fit decision.
    pub(crate) fn mount(self, folded: bool) -> Option<AnyElement> {
        self.mount_form(usize::from(folded))
    }

    /// Mount exactly one face. Zero selects the body, one the first alternative and so on.
    pub(crate) fn mount_form(self, form: usize) -> Option<AnyElement> {
        let child = if form == 0 {
            self.body
        } else {
            self.folded.into_iter().nth(form - 1)?.1
        };
        Some(self.anchor.mount(child))
    }
}

/// Avoid a leased panel: only a chart button outside the strip needs to resolve this address.
/// The originating shell owns the group, even when the mark belongs to another window.
pub(crate) fn chart_target(
    b: &Backend,
    group: &str,
    window: AnyWindowHandle,
    cx: &App,
) -> Option<ChartTarget> {
    window_targets(b, group, window, cx)?.current
}

/// A stale group owner must never borrow a replacement window's chart choice.
fn window_targets(
    b: &Backend,
    group: &str,
    window: AnyWindowHandle,
    cx: &App,
) -> Option<ControlTargets> {
    if b.group_windows.get(group)?.window_id() != window.window_id() {
        return None;
    }
    control_targets(b, group, cx)
}

/// Reuse one of these for the keys and faces of a single row in one frame. It never
/// outlives that pass. Even an absent strip is resolved only once.
#[derive(Default)]
pub(crate) struct RowControls {
    targets: OnceCell<Option<ControlTargets>>,
    header: OnceCell<Rc<HeaderInputs>>,
    trading: OnceCell<trading::Facts>,
    /// Live comparisons read the installed journal. Scene painters must read the local draft.
    rows: Option<crate::chrome::lite::LiteView>,
}

impl RowControls {
    /// One cheap snapshot per row, retaining the editor's definition source only when present.
    pub(crate) fn for_rows(rows: &crate::chrome::lite::LiteView) -> Self {
        Self {
            rows: Some(rows.clone()),
            ..Self::default()
        }
    }

    /// Done can recheck the price outside a frame. Building even an unmounted widget
    /// there leaves its callbacks in the element arena without a frame to retire them.
    pub(crate) fn fixed_width(
        &self,
        item: &Item,
        row: &BarId,
        group: &str,
        window: AnyWindowHandle,
        backend: &Entity<Backend>,
        cx: &App,
    ) -> Option<f32> {
        let host = ControlHost {
            window,
            group,
            row,
            host: row.as_str(),
            place: item.place().as_str(),
            count: item.count(),
            tab: None,
        };
        if unavailable(item.key(), group, backend, cx).is_some() {
            return None;
        }
        let width = match item.key() {
            controls::CORE => header::width::core(backend.read(cx), group, cx),
            controls::TRADE_MODE => {
                let b = backend.read(cx);
                let emu =
                    crate::chrome::terminal_chrome::scoped_readouts(b, b.scoped_trade_core(group))
                        .1?;
                header::width::trade_mode(emu, cx)
            }
            controls::STOP => crate::controls::toolbar::stop_width(cx),
            controls::SIZES => self.trade(&host, backend, cx).size_width(cx),
            _ => return None,
        };
        Some(width.ceil())
    }

    /// Lookup stays lazy for rows with no chart buttons. The native renderer already
    /// owns its strip and never enters here while rendering it.
    fn target(&self, host: &ControlHost<'_>, b: &Backend, cx: &App) -> Option<ChartTarget> {
        self.targets
            .get_or_init(|| window_targets(b, host.group, host.window, cx))
            .as_ref()
            .and_then(|targets| targets.for_place(host).cloned())
    }
}

/// Reuse the shelf's availability rules before asking any painter for an account readout.
/// Only the own-sizes face may have to read the chart under the pointer.
pub(crate) fn unavailable(
    control: &str,
    group: &str,
    backend: &Entity<Backend>,
    cx: &App,
) -> Option<Reason> {
    spare::unavailable(control, window_facts(Some(control), group, backend, cx))
}

/// A shelf needs all availability reasons at once. A single painter can restrict the reads
/// to the facts its control needs, without waking on unrelated chart changes.
pub(crate) fn window_facts(
    control: Option<&str>,
    group: &str,
    backend: &Entity<Backend>,
    cx: &App,
) -> WindowFacts {
    let b = backend.read(cx);
    WindowFacts {
        auto_overview: b.is_auto_overview_scope(group),
        has_market: control.is_some_and(|key| key != controls::MARKET)
            || b.scoped_trade_core(group)
                .and_then(|id| super::market_badge::caption(id, &b.session))
                .is_some(),
        has_trade_mode: control.is_some_and(|key| key != controls::TRADE_MODE)
            || super::terminal_chrome::scoped_readouts(b, b.scoped_trade_core(group))
                .1
                .is_some(),
        detached_charts: control.is_none_or(|key| key == controls::GATHER)
            && b.detached_chart_windows.iter().any(|(g, _)| g == group),
        has_size_core: control.is_some_and(|key| key != controls::OWN_TRADE)
            || b.header_chart_core(group).is_some()
            || crate::controls::toolbar::effective_chart_display_core(backend, group, cx).is_some(),
    }
}

/// A control keeps the same redraw dependencies when moved away from its original row.
/// Presentation, placement order and transient shell state belong to the enclosing region.
#[derive(PartialEq)]
pub(crate) enum Facts {
    Hidden(Reason),
    Header(header::Facts),
    Trading(trading::Facts),
    Chart(chart::Facts),
    Panels(panels::Facts),
    Button(Box<own::Snapshot>),
}

/// Standalone fixture controls exercise the same dispatcher as a row.
#[cfg(test)]
pub(crate) fn facts(
    control: &str,
    host: &ControlHost<'_>,
    backend: &Entity<Backend>,
    cx: &App,
) -> Option<Facts> {
    RowControls::default().facts(control, host, backend, cx)
}

/// A fixture painting a single placement has no neighbouring controls to share inputs with.
#[cfg(test)]
pub(crate) fn draw(
    control: &str,
    host: ControlHost<'_>,
    backend: &Entity<Backend>,
    shell: Option<&Entity<Shell>>,
    palette: MoonPalette,
    cx: &App,
) -> Option<Drawn> {
    RowControls::default().draw(control, host, backend, shell, palette, cx)
}

impl RowControls {
    /// A detached window has no active toolbar frame to share. Resolve its inputs
    /// only once, including when a panel both measures and records its redraw key.
    pub(crate) fn trade(
        &self,
        host: &ControlHost<'_>,
        backend: &Entity<Backend>,
        cx: &App,
    ) -> trading::Facts {
        self.trading
            .get_or_init(|| trading::facts(host, backend, cx))
            .clone()
    }

    /// Read only backend data here, even when called while the shell is rendering. An owner
    /// without a complete snapshot declines replay instead of leaving an old face on screen.
    pub(crate) fn facts(
        &self,
        control: &str,
        host: &ControlHost<'_>,
        backend: &Entity<Backend>,
        cx: &App,
    ) -> Option<Facts> {
        #[cfg(test)]
        tests::record_facts(host.row);
        if control == moon_core::config::presets::sections::bars::OWN_BUTTON {
            return own::snapshot(host, self.rows.as_ref(), backend, cx)
                .map(|state| Facts::Button(Box::new(state)));
        }
        if let Some(reason) = unavailable(control, host.group, backend, cx) {
            return Some(Facts::Hidden(reason));
        }
        Some(match controls::home(control)? {
            BarId::Header => Facts::Header(header::facts(&self.header, control, host, backend, cx)),
            BarId::Trading => Facts::Trading(self.trade(host, backend, cx)),
            BarId::Chart if control != controls::GATHER => {
                Facts::Chart(chart::facts(self, control, host, backend, cx)?)
            }
            BarId::Chart | BarId::Detects => {
                Facts::Panels(panels::facts(control, host, backend, cx)?)
            }
            BarId::Panel(_) => return None,
        })
    }

    /// All four rows and custom panels enter here. The shell can be absent in detached windows.
    /// Borrow it only in callbacks, never during its own render.
    pub(crate) fn draw(
        &self,
        control: &str,
        mut host: ControlHost<'_>,
        backend: &Entity<Backend>,
        shell: Option<&Entity<Shell>>,
        palette: MoonPalette,
        cx: &App,
    ) -> Option<Drawn> {
        if control == moon_core::config::presets::sections::bars::OWN_BUTTON {
            return own::draw(&host, self.rows.as_ref(), backend, cx);
        }
        let owner = controls::home(control)?;
        if host.count == Some(0) || unavailable(control, host.group, backend, cx).is_some() {
            return None;
        }
        if matches!(host.row, BarId::Panel(_))
            && !crate::panels::buttons_panel::accepts(&host, shell.is_some())
        {
            return None;
        }
        match owner {
            BarId::Header => header::draw(control, &host, backend, shell, palette, cx),
            BarId::Trading => trading::draw(
                self.trade(&host, backend, cx),
                control,
                &host,
                backend,
                shell,
                palette,
                cx,
            ),
            BarId::Chart if control != controls::GATHER => {
                if *host.row != BarId::Chart {
                    host.tab = self.target(&host, backend.read(cx), cx);
                }
                chart::draw(control, &host, backend, shell, palette, cx)
            }
            BarId::Chart | BarId::Detects => {
                panels::draw(control, &host, backend, shell, palette, cx)
            }
            BarId::Panel(_) => None,
        }
    }
}
