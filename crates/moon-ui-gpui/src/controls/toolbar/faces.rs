//! The same trading widgets serve a fitted native row and a placement in any other host.

use std::{cell::Cell, rc::Rc};

use super::editors::Address;
use super::*;
use crate::chrome::controls::{ControlHost, Drawn, PopupAnchor};
use moon_core::config::presets::sections::bars::controls;

/// A placement chooses its own caption, level of detail and number of slots.
/// The underlying trading state is shared by every copy.
pub(super) enum Face {
    Sizes(
        strips::FittedCells,
        Option<SharedString>,
        Option<Entity<Cell<usize>>>,
    ),
    Sells(strips::FittedCells, Option<SharedString>),
    WrappedSells(Vec<strips::FittedCells>),
    Leverage {
        caption: Option<SharedString>,
        max: bool,
        has_core: bool,
        value_color: u32,
        max_color: u32,
    },
    Stop {
        toggle: bool,
        value: bool,
        color: u32,
    },
    TakeProfit,
}

/// An irreducible stop contains both its toggle and the clickable value.
pub(crate) fn stop_width(cx: &App) -> f32 {
    sl_toggle_width(cx) + design::ui_value(cx, design::CHROME_GAP) + design::font_w(cx, SL_W)
}

/// The compact amount shown at the zoom limit is independent of the configured cell count.
pub(crate) fn size_minimum(values: [f64; 6], selected: usize, cx: &App) -> f32 {
    strips::FittedCells::fit_density(
        cx,
        strips::size_labels(values),
        6,
        moon_ui::MoonSegmentDensity::Compact,
    )
    .for_size(1, strips::SizeFocus::selected(selected, None))
    .total_width()
    .ceil()
}

impl ToolbarInputs {
    /// Share the trading row's final contraction when the strip visits the header.
    pub(crate) fn size_width(&self, cx: &App) -> f32 {
        size_minimum(self.state.size_values, self.state.size_sel, cx)
    }
}

/// A placement has its own sliding interval. All probes start from the last mounted one,
/// even when a wider candidate is measured before the winning narrow form.
pub(crate) struct PlacedSizes {
    faces: Rc<Faces>,
    address: Address,
    start: Entity<Cell<usize>>,
    focus: strips::SizeFocus,
    compact: strips::FittedCells,
    count: usize,
}

impl PlacedSizes {
    /// Keep a full copy for ordinary fitting. Contract only after optional controls have folded.
    pub(crate) fn shorten(&self, face: &mut Drawn, room: f32) -> usize {
        let mut cells = self.compact.for_size(self.count, self.focus);
        while cells.count() > 1 && cells.total_width().ceil() > room {
            cells = self.compact.for_size(cells.count() - 1, self.focus);
        }
        let count = cells.count();
        face.width = cells.total_width().ceil();
        face.body = self.faces.element(
            Face::Sizes(cells, None, Some(self.start.clone())),
            design::CHROME_GAP,
            Some(self.address.clone()),
        );
        face.folded.clear();
        count
    }
}

/// Data resolved from the window and the trading targets before fitting the row.
pub(super) struct Faces {
    pub(super) inputs: Rc<ToolbarInputs>,
    // A row may discard every measured form before layout. None can own a window or backend.
    pub(super) backend: WeakEntity<Backend>,
    pub(super) group: String,
    pub(super) shell: Option<WeakEntity<Shell>>,
    pub(super) p: MoonPalette,
    pub(super) max_order: MaxCeiling,
    pub(super) max_value: String,
    pub(super) max_tip: String,
}

impl Faces {
    /// Resolve the exchange cap and its explanation from one scope.
    pub(super) fn new(
        inputs: Rc<ToolbarInputs>,
        backend: &Entity<Backend>,
        group: &str,
        shell: Option<&Entity<Shell>>,
        p: MoonPalette,
    ) -> Rc<Self> {
        let max_order = if inputs.scope.0 {
            MaxCeiling::out_of_scope()
        } else {
            inputs.ceiling
        };
        Rc::new(Self {
            backend: backend.downgrade(),
            group: group.to_owned(),
            shell: shell.map(Entity::downgrade),
            p,
            max_order,
            max_value: max_order.format_compact(|v| fmt::short(v, fmt::Form::Label), &inputs.quote),
            max_tip: max_order.tooltip(&inputs.quote),
            inputs,
        })
    }

    /// The shell can be leased while a row measures. Hold the widgets until layout.
    pub(super) fn element(
        self: &Rc<Self>,
        face: Face,
        gap: f32,
        address: Option<Address>,
    ) -> AnyElement {
        TradeWidget {
            faces: self.clone(),
            face,
            gap,
            address,
        }
        .into_any_element()
    }

    /// Load the interval in the owning window. The header has an active shell lease and
    /// passes its editor explicitly instead of reading the shell again.
    pub(super) fn placed_sizes(
        self: &Rc<Self>,
        host: &ControlHost<'_>,
        editing: Option<usize>,
        start: Entity<Cell<usize>>,
        cx: &App,
    ) -> Option<Box<PlacedSizes>> {
        let count = host.count?;
        let state = &self.inputs.state;
        let focus = strips::SizeFocus::at(&start, state.size_sel, editing, cx);
        Some(Box::new(PlacedSizes {
            faces: self.clone(),
            address: Address::of(host, controls::SIZES),
            start,
            focus,
            compact: strips::FittedCells::fit_density(
                cx,
                strips::size_labels(state.size_values),
                6,
                moon_ui::MoonSegmentDensity::Compact,
            ),
            count,
        }))
    }

    /// Measure the available forms. The native host shares this snapshot across placements
    /// and can call it directly without the visiting row's availability check.
    pub(super) fn draw(
        self: &Rc<Self>,
        control: &str,
        host: &ControlHost<'_>,
        sizes: Option<&PlacedSizes>,
        cx: &App,
    ) -> Option<Drawn> {
        let backend = self.backend.upgrade()?;
        let state = &self.inputs.state;
        let p = self.p;
        let address = Address::of(host, control);
        let widget = |face| self.element(face, design::CHROME_GAP, Some(address.clone()));
        let gap = design::ui_value(cx, design::CHROME_GAP);
        let text =
            |s: &str| design::ui_text_width_zoomed(cx, s, design::BODY_TEXT, 400., true).ceil();
        let mut folded = Vec::new();
        let mut narrow_menu: Option<Box<dyn FnOnce(f32) -> AnyElement>> = None;
        let (width, body) = match control {
            controls::OWN_TRADE => (
                own_trade_toggle_width(cx),
                own_trade_toggle(
                    state.size_core.filter(|_| !self.inputs.scope.0),
                    state.size_source == ManualSource::CoreOwn,
                    &backend,
                    design::theme_installs_roles(cx),
                )?,
            ),
            controls::SIZES | controls::SELLS => {
                let count = host.count?;
                let size = control == controls::SIZES;
                let (labels, caption) = if size {
                    (strips::size_labels(state.size_values), size_caption_text())
                } else {
                    (strips::sell_labels(state.sell_pcts), SELL_CAPTION.into())
                };
                let make = |cells, caption| {
                    widget(if size {
                        Face::Sizes(cells, caption, sizes.map(|strip| strip.start.clone()))
                    } else {
                        Face::Sells(cells, caption)
                    })
                };
                let (cells, compact) = if let Some(strip) = sizes {
                    (
                        strips::FittedCells::fit(cx, labels, 6).for_size(count, strip.focus),
                        strip.compact.for_size(count, strip.focus),
                    )
                } else {
                    (
                        strips::FittedCells::fit(cx, labels.clone(), count),
                        strips::FittedCells::fit_density(
                            cx,
                            labels,
                            count,
                            moon_ui::MoonSegmentDensity::Compact,
                        ),
                    )
                };
                if !size
                    && matches!(
                        host.row,
                        moon_core::config::presets::sections::bars::BarId::Panel(_)
                    )
                {
                    let faces = Rc::clone(self);
                    let source = address.clone();
                    let compact = compact.clone();
                    narrow_menu = Some(Box::new(move |room| {
                        faces.element(
                            Face::WrappedSells(compact.lines(room)),
                            design::CHROME_GAP,
                            Some(source),
                        )
                    }));
                }
                if size {
                    folded.push((
                        cells.total_width() + text(SIZE_UNIT) + gap,
                        make(cells.clone(), Some(SIZE_UNIT.into())),
                    ));
                }
                folded.push((cells.total_width(), make(cells.clone(), None)));
                if compact.total_width() < cells.total_width() {
                    folded.push((compact.total_width(), make(compact, None)));
                }
                (
                    cells.total_width() + text(&caption) + gap,
                    make(cells, Some(caption)),
                )
            }
            controls::STOP => {
                let color = if state.sl_present {
                    design::danger_color(p)
                } else {
                    design::readout_color(p, false)
                };
                (
                    stop_width(cx),
                    widget(Face::Stop {
                        toggle: true,
                        value: true,
                        color,
                    }),
                )
            }
            key if key == LiteControl::Leverage.key() => {
                let caption: SharedString = t!("toolbar.max_order_short").to_string().into();
                let make = |caption| {
                    widget(Face::Leverage {
                        caption,
                        max: true,
                        has_core: self.inputs.scope.1.is_some(),
                        value_color: design::readout_color(p, state.lev_value.is_some()),
                        max_color: design::readout_color(p, self.max_order.value().is_some()),
                    })
                };
                let compact = design::font_w(cx, LEV_W) + gap + text(&self.max_value);
                folded.push((compact, make(None)));
                (compact + gap + text(&caption), make(Some(caption)))
            }
            key if key == LiteControl::TakeProfit.key() => {
                (design::font_w(cx, TP_W), widget(Face::TakeProfit))
            }
            key if key == LiteControl::Live.key() => (
                live_button_width(cx),
                live_button(&backend, state.follow, state.per_chart, p, cx),
            ),
            key => {
                let launcher = LAUNCHER_FOLD_ORDER
                    .into_iter()
                    .find(|l| l.lite_control().key() == key)?;
                let glyph = design::glyph_btn_w(cx);
                let target = launch_target(launcher, &self.group, None);
                if launcher == Launcher::ProfitMonitor {
                    (glyph, open_window_button(target, backend.clone(), p, cx))
                } else {
                    let width = launcher_label_width(cx, &target.label);
                    folded.push((glyph, open_window_button(target, backend.clone(), p, cx)));
                    let label = launch_target(launcher, &self.group, Some(width));
                    let button = open_window_button(label, backend.clone(), p, cx);
                    (
                        width,
                        div()
                            .flex_none()
                            .font_family(design::ui_font())
                            .child(button)
                            .into_any_element(),
                    )
                }
            }
        };
        Some(Drawn {
            narrow_menu,
            width,
            body,
            folded,
            anchor: PopupAnchor::new(host.key()),
        })
    }
}

/// The shell can measure a header directly or defer it to a cached child view.
/// Use the shell's path in both cases so a first click cannot slide the strip before the second.
pub(crate) fn header_origins(
    lite: &LiteView,
    window: &mut Window,
    cx: &mut App,
) -> std::collections::HashMap<String, Entity<Cell<usize>>> {
    use moon_core::config::presets::sections::bars::BarId;
    if lite.is_native(&BarId::Header) {
        return Default::default();
    }
    lite.row(&BarId::Header)
        .iter()
        .filter(|item| item.shown() && item.key() == controls::SIZES)
        .map(|item| {
            let place = item.place().as_str();
            let id = SharedString::from(format!("header-size-origin:{place}"));
            (place.to_owned(), strips::SizeFocus::origin(id, window, cx))
        })
        .collect()
}

/// Header measurements run under the shell lease. Use the same input snapshot as the other visitors.
pub(crate) fn header_sizes(
    inputs: Rc<ToolbarInputs>,
    host: &ControlHost<'_>,
    backend: &Entity<Backend>,
    shell: &Entity<Shell>,
    editing: Option<usize>,
    start: Entity<Cell<usize>>,
    cx: &mut App,
) -> Option<(Drawn, Box<PlacedSizes>)> {
    let faces = Faces::new(
        inputs,
        backend,
        host.group,
        Some(shell),
        MoonPalette::active(cx),
    );
    let sizes = faces.placed_sizes(host, editing, start, cx)?;
    Some((faces.draw(controls::SIZES, host, Some(&sizes), cx)?, sizes))
}

/// Measure the exact snapshot compared by the region, retaining this placement's own host.
pub(crate) fn draw_control(
    inputs: Rc<ToolbarInputs>,
    control: &str,
    host: &ControlHost<'_>,
    backend: &Entity<Backend>,
    shell: Option<&Entity<Shell>>,
    p: MoonPalette,
    cx: &App,
) -> Option<Drawn> {
    Faces::new(inputs, backend, host.group, shell, p).draw(control, host, None, cx)
}

/// Resolve the editor from the mounted widget, never from a measured candidate.
#[derive(IntoElement)]
struct TradeWidget {
    faces: Rc<Faces>,
    face: Face,
    gap: f32,
    address: Option<Address>,
}

impl RenderOnce for TradeWidget {
    /// Only the selected form may insert an input or a controlled MoonPopover into the tree.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let f = &self.faces;
        let Some(backend) = f.backend.upgrade() else {
            return div().into_any_element();
        };
        let shell = f.shell.as_ref().and_then(WeakEntity::upgrade);
        let state = &f.inputs.state;
        let p = f.p;
        let editor = match self.address {
            Some(address) => {
                EditorHost::mounted(shell.as_ref(), address, &backend, &f.group, window, cx)
            }
            None => EditorHost { shell, place: None },
        };
        let section = |cx: &App| design::chrome_section(cx).gap(design::ui_px(cx, self.gap));
        let tip = |matches: bool, rejected: Option<SharedString>| {
            (!matches)
                .then(|| SharedString::from(t!("toolbar.core_manual_mismatch").to_string()))
                .or(rejected)
        };
        match self.face {
            Face::Sizes(cells, caption, start) => {
                if let Some(start) = start {
                    cells.remember(&start, cx);
                }
                let owner = state
                    .size_core
                    .filter(|_| state.size_source == ManualSource::CoreOwn);
                let strip = size_strip(
                    &cells,
                    f.inputs.slots.sizes,
                    state.size_sel,
                    editor.inline(false, cx),
                    backend.clone(),
                    state.size_matches_display.then(|| (f.group.clone(), owner)),
                    editor,
                );
                let rejection = core_config_rejection_caption(
                    state
                        .core_config_edit
                        .as_ref()
                        .and_then(|row| row.mismatches.as_ref()),
                );
                captioned_strip(
                    "toolbar-size-caption",
                    caption,
                    p,
                    strip,
                    tip(state.size_matches_display, rejection),
                    self.gap,
                    cx,
                )
                .into_any_element()
            }
            Face::WrappedSells(lines) => {
                let mut stack = moon_ui::v_flex()
                    .flex_none()
                    .items_start()
                    .gap(design::ui_px(cx, 4.));
                let mut end = 0;
                for line in lines {
                    end += line.count();
                    let child = sell_strip(
                        &line,
                        f.inputs.slots.sells,
                        state.sell_slot.filter(|_| !state.manual_on),
                        editor.inline(true, cx),
                        backend.clone(),
                        state
                            .tp_target
                            .as_ref()
                            .map(|target| (f.group.clone(), target.core)),
                        editor.clone(),
                    );
                    stack = stack.child(
                        h_flex()
                            .flex_none()
                            .id(("panel-sell-line", end))
                            .debug_selector(move || format!("panel-sell-end-{end}"))
                            .child(child),
                    );
                }
                captioned_strip(
                    "toolbar-sell-caption",
                    None,
                    p,
                    stack,
                    tip(state.write_matches_display, f.inputs.sell_rejection.clone()),
                    self.gap,
                    cx,
                )
                .into_any_element()
            }
            Face::Sells(cells, caption) => {
                let strip = sell_strip(
                    &cells,
                    f.inputs.slots.sells,
                    state.sell_slot.filter(|_| !state.manual_on),
                    editor.inline(true, cx),
                    backend.clone(),
                    state
                        .tp_target
                        .as_ref()
                        .map(|target| (f.group.clone(), target.core)),
                    editor,
                );
                captioned_strip(
                    "toolbar-sell-caption",
                    caption,
                    p,
                    strip,
                    tip(state.write_matches_display, f.inputs.sell_rejection.clone()),
                    self.gap,
                    cx,
                )
                .into_any_element()
            }
            Face::Leverage {
                caption,
                max,
                has_core,
                value_color,
                max_color,
            } => {
                let popup = editor.popup(TradeMetric::Lev, cx);
                let available = has_core && state.lev_value.is_some();
                section(cx)
                    .child(metric_button(
                        TradeMetric::Lev,
                        f.inputs.leverage.clone(),
                        state.lev_value.clone().unwrap_or_else(|| DASH.to_string()),
                        value_color,
                        design::font_w(cx, LEV_W),
                        popup.is_some(),
                        false,
                        available,
                        state.lev_unset_tip.clone().map(SharedString::from),
                        popup,
                        editor,
                        p,
                        cx,
                    ))
                    .when(max, |section| {
                        section
                            .children(caption.map(|text| strip_caption(text, p, cx)))
                            .child(
                                div()
                                    .id("toolbar-max-order")
                                    .flex_none()
                                    .child(f.max_order.toolbar_readout(
                                        f.max_value.clone(),
                                        max_color,
                                        cx,
                                    ))
                                    .tooltip(text_tooltip(f.max_tip.clone())),
                            )
                    })
                    .into_any_element()
            }
            Face::Stop {
                toggle,
                value,
                color,
            } => {
                let mut row = section(cx);
                if toggle {
                    row = row.child(sl_toggle(
                        state.sl_on,
                        state.sl_target.clone(),
                        backend.clone(),
                        f.group.clone(),
                        design::theme_installs_roles(cx),
                    ));
                }
                if value {
                    let popup = editor.popup(TradeMetric::Sl, cx);
                    let enabled = popup.is_some()
                        || TradeMetric::Sl.available_with(
                            f.inputs.scope.1.is_some(),
                            state.sl_on,
                            state.manual_on,
                            state.sl_target.is_none(),
                        );
                    row = row.child(metric_button(
                        TradeMetric::Sl,
                        state.sl_target.clone(),
                        state.sl_value.clone(),
                        color,
                        design::font_w(cx, SL_W),
                        popup.is_some(),
                        false,
                        enabled,
                        (!state.sl_present)
                            .then(|| SharedString::from(t!("toolbar.sl_unset_tip").to_string())),
                        popup,
                        editor,
                        p,
                        cx,
                    ));
                }
                row.into_any_element()
            }
            Face::TakeProfit => {
                let popup = editor.popup(TradeMetric::Tp, cx);
                let tip = (!state.manual_on).then(|| {
                    if state.tp_engaged {
                        t!("toolbar.tp_main_active_hint").to_string()
                    } else {
                        t!(
                            "toolbar.tp_fixed_active_hint",
                            n = state.sell_slot.unwrap_or_default()
                        )
                        .to_string()
                    }
                });
                metric_button(
                    TradeMetric::Tp,
                    state.tp_target.clone(),
                    state.tp_value.clone(),
                    p.blue,
                    design::font_w(cx, TP_W),
                    popup.is_some(),
                    state.tp_engaged && !state.manual_on,
                    state.tp_target.is_some() || popup.is_some(),
                    tip.map(SharedString::from),
                    popup,
                    editor,
                    p,
                    cx,
                )
                .into_any_element()
            }
        }
    }
}
