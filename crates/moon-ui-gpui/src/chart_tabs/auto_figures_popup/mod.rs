//! The "Auto figures" popup: which auto-figure rows a KIND of chart draws, in which order, and
//! whether the feature is on at all — and which of Main's the Screener picks coins by.
//!
//! The captions popup's shape (`labels_popup`): one line per row — order, visibility, a sample of
//! its line, its name, its timeframe, removal — and an "add" menu. What a row LOOKS FOR and how it
//! looks is a different question with a few dozen settings, answered in its own dialog
//! ([`crate::panels::open_auto_figure_row_editor`]), opened from the row's name.
//!
//! Unlike the captions, these settings are stored per tab KIND only: the popup edits the default of
//! the kind its target IS, and every chart of that kind follows. ⧉ copies the set to other kinds,
//! the way the captions' ⧉ stores a default for the kinds it names.
//!
//! Main's list serves two places ([`AutoFigureSet`]): the chart, and the Screener's Levels tab, which
//! shows this same popup. Opened from either it has the same rows, each with two switches side by
//! side — drawn on the chart, picking coins in the Levels tab. The opacity is the place's own, and the
//! line under the title says whose. The master switch is the chart's: in the Levels tab the marks
//! alone say which rows pick.
//!
//! Master switch off keeps every row — dimmed and still editable — and stops the detectors.
//!
//! Under it, whether the lines take the mouse only while Ctrl is held (`AutoFiguresCfg::
//! modifier_only`, on by default), so a right-drag across the chart does not catch on them.
//!
//! Under the switch, one opacity for the whole block (`AutoFiguresCfg::opacity`): a row of steps,
//! the graphics popup's control for its own opacities, because every other control here reads its
//! value straight from the configuration and a slider would need a state entity on each host.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::config::auto_figures::{AutoFigureRow, AutoFigureSet, AutoFiguresCfg};
use moon_core::config::{ChartTabKind, ChartTheme};
use moon_ui::{
    MoonButton, MoonButtonVariant, MoonCheckbox, MoonPalette, MoonPopover, MoonPopoverPlacement,
    h_flex, v_flex,
};
use rust_i18n::t;

use super::apply_row::ApplyPress;
use super::common::{LayoutPopupHost, seg_row};
use super::graphics_popup::{nearest, percent_label};
use super::lite::{strip_button_face, strip_icon_button};
use super::popup_slot::ChartPopup;
use crate::chrome::lite::LiteControl;
use crate::panels::{
    ChartPanel, popup_apply_all_button, popup_close_button, popup_group, popup_group_inset_px,
    popup_title, write_auto_figures,
};
use crate::{Backend, design};

mod rows;
pub(crate) mod status;

#[cfg(test)]
mod tests;

use status::RowStatus;

/// The mark of a row the Screener's Levels tab picks coins by.
pub(crate) const PICK_GLYPH: &str = "▦";
/// Width of one micro glyph button (↑ ↓ 👁 ▦ ×).
const MICRO_W: f32 = 20.0;
/// Micro buttons on a row line, [`PICK_GLYPH`]'s aside.
const MICRO_COUNT: f32 = 4.0;
/// Width of the line sample.
const SWATCH_W: f32 = 26.0;
/// Width of the row's name button, which is also what opens its editor.
const NAME_W: f32 = 150.0;
/// Width of the timeframe column.
const TF_W: f32 = 40.0;
/// Gap between two controls on one line.
const ROW_GAP: f32 = 2.0;
/// Slack over the computed line width, for a trigger that renders wider than asked.
const ROW_SLACK: f32 = 10.0;
/// The block opacities offered, in display order. The shipped 40 % is one of them, and so are
/// both bounds the repair keeps (`AF_OPACITY_MIN`, `AF_OPACITY_MAX`), so every stored value lights
/// the step nearest it.
const OPACITY_STEPS: [f32; 6] = [0.1, 0.25, 0.4, 0.6, 0.8, 1.0];

/// Popup CONTENT width, derived from the row line rather than guessed — the captions popup's
/// lesson: two numbers that have to agree end with only one of them changed.
fn content_width(set: AutoFigureSet, cx: &App) -> Pixels {
    let micros = MICRO_COUNT + if set.picks_coins() { 1.0 } else { 0.0 };
    let line = micros * MICRO_W + SWATCH_W + NAME_W + TF_W + (micros + 3.0) * ROW_GAP + ROW_SLACK;
    px(design::font_w(cx, line) + popup_group_inset_px(cx))
}

/// Host of the auto-figures popup on a chart: the tab strip (its active tab) or a detached window.
/// It edits the default of the kind its target IS, and gets [`FigureSetHost`] from what every chart
/// popup host already has.
pub(super) trait AutoFiguresPopupHost: LayoutPopupHost {
    /// Every chart panel the popup's target draws with — where the per-row status comes from.
    fn auto_figure_panels(&self, cx: &App) -> Vec<Entity<ChartPanel>>;
}

/// What the popup needs of whoever shows it: what it edits, and its open state.
///
/// Apart from [`AutoFiguresPopupHost`] because the place is not always a chart: the Screener's
/// Levels tab has no panels and no other chart popup.
pub(crate) trait FigureSetHost: Sized + 'static {
    fn figure_backend(&self) -> &Entity<Backend>;
    /// What the popup is open for.
    fn figure_set(&self, cx: &App) -> AutoFigureSet;
    /// Whether the popup is up.
    fn figure_popup_open(&self) -> bool;
    /// The popover reports it was opened or closed.
    fn report_figure_popup(&mut self, open: bool, cx: &mut Context<Self>);
    /// Put the popup up or take it down.
    fn show_figure_popup(&mut self, show: bool, cx: &mut Context<Self>);

    /// A screener owns its set for the whole dialog. Charts additionally check the placement.
    fn after_editor(&self, owner: Entity<Self>) -> impl Fn(&mut App) + 'static {
        move |app| owner.update(app, |host, cx| host.resume_auto_figures_popup(cx))
    }

    /// One status mark per row, for a host whose rows ran on charts it can ask.
    fn figure_statuses(&self, rows: &[AutoFigureRow], _cx: &App) -> Vec<Option<RowStatus>> {
        vec![None; rows.len()]
    }

    /// The ⧉ press that copies the set to kinds of chart; `None` for a host that does not offer it.
    fn copy_press(&self) -> Option<&ApplyPress> {
        None
    }

    fn copy_press_mut(&mut self) -> Option<&mut ApplyPress> {
        None
    }

    /// Arm or close the ⧉ row.
    fn arm_copy_press(&mut self, _cx: &mut Context<Self>) {}

    /// The set may have been rewritten. For a host whose own drawing follows it; a chart observes
    /// the backend instead.
    fn figure_set_written(&mut self, _cx: &mut Context<Self>) {}

    /// The set as the popup draws it.
    ///
    /// Asked while drawing, like [`Self::figure_theme`]: a host that must not repaint for every
    /// change of `Backend` answers both from what it holds, since a read during a draw makes the
    /// window follow what was read.
    fn figure_cfg(&self, cx: &App) -> AutoFiguresCfg {
        stored_cfg(self.figure_backend(), self.figure_set(cx), cx)
    }

    /// Resolve samples at their owner. The Screener supplies its own cached theme.
    fn figure_theme(&self, cx: &App) -> ChartTheme;

    /// Take the popup off screen while its row editor is up — a popover paints ABOVE the dialog's
    /// overlay — keeping an armed ⧉ row for the way back, as the captions popup does.
    fn suspend_auto_figures_popup(&mut self, cx: &mut Context<Self>) {
        self.switch_figure_popup(false, cx);
    }

    /// Put the popup back after the editor closes, keeping an armed ⧉ row. The editor may have
    /// written the set.
    fn resume_auto_figures_popup(&mut self, cx: &mut Context<Self>) {
        self.switch_figure_popup(true, cx);
        self.figure_set_written(cx);
    }

    /// [`Self::show_figure_popup`] that leaves the ⧉ row as it was.
    fn switch_figure_popup(&mut self, show: bool, cx: &mut Context<Self>) {
        let press = self.copy_press().cloned();
        self.show_figure_popup(show, cx);
        if let (Some(kept), Some(press)) = (press, self.copy_press_mut()) {
            *press = kept;
        }
    }
}

impl<T: AutoFiguresPopupHost> FigureSetHost for T {
    /// Returning from a figure dialog must not open another tab's settings.
    fn after_editor(&self, owner: Entity<Self>) -> impl Fn(&mut App) + 'static {
        let target = super::placed::Pending::new(self);
        move |app| {
            if target.accepts(&owner, app) {
                owner.update(app, |host, cx| host.resume_auto_figures_popup(cx));
            }
        }
    }

    /// Both detached and attached charts carry their workspace in the popup target.
    fn figure_theme(&self, cx: &App) -> ChartTheme {
        self.backend()
            .read(cx)
            .workspace_chart_theme(self.spec_group())
            .clone()
    }

    fn figure_backend(&self) -> &Entity<Backend> {
        self.backend()
    }

    fn figure_set(&self, cx: &App) -> AutoFigureSet {
        self.source_kind(cx).into()
    }

    fn figure_popup_open(&self) -> bool {
        self.popup_shows(ChartPopup::AutoFigures)
    }

    fn report_figure_popup(&mut self, open: bool, cx: &mut Context<Self>) {
        self.report_chart_popup(ChartPopup::AutoFigures, open, cx);
    }

    /// Ownership of the one popup slot is checked by the slot.
    fn show_figure_popup(&mut self, show: bool, cx: &mut Context<Self>) {
        match show {
            true => self.open_chart_popup(ChartPopup::AutoFigures, cx),
            false => self.close_chart_popup(ChartPopup::AutoFigures, cx),
        }
    }

    /// The worst mark across the target's panes.
    fn figure_statuses(&self, rows: &[AutoFigureRow], cx: &App) -> Vec<Option<RowStatus>> {
        let outcomes: Vec<_> = self
            .auto_figure_panels(cx)
            .iter()
            .flat_map(|panel| panel.read(cx).auto_row_outcomes())
            .collect();
        status::merge(outcomes, rows)
    }

    fn copy_press(&self) -> Option<&ApplyPress> {
        Some(self.apply_press())
    }

    fn copy_press_mut(&mut self) -> Option<&mut ApplyPress> {
        Some(self.apply_press_mut())
    }

    fn arm_copy_press(&mut self, cx: &mut Context<Self>) {
        self.arm_apply_press(cx);
    }
}

/// The stored set, SANITIZED: a write starts from this value, so reading a hand-edited impossibility
/// would persist it back untouched.
pub(crate) fn stored_cfg(
    backend: &Entity<Backend>,
    set: AutoFigureSet,
    cx: &App,
) -> AutoFiguresCfg {
    let mut cfg = backend.read(cx).layout.auto_figures_of(set);
    cfg.sanitize();
    cfg
}

/// Edit the host's set through the one write door, then tell and repaint the host.
pub(super) fn write_cfg<T: FigureSetHost>(
    entity: &Entity<T>,
    app: &mut App,
    f: impl FnOnce(&mut AutoFiguresCfg),
) {
    let (backend, set) = {
        let host = entity.read(app);
        (host.figure_backend().clone(), host.figure_set(app))
    };
    write_auto_figures(&backend, set, app, f);
    entity.update(app, |host, cx| {
        host.figure_set_written(cx);
        cx.notify();
    });
}

/// The ⧉ row: which kinds the set is stored for, and the two buttons that store or reset it.
///
/// The captions' ⧉ walks tabs and per-tab overrides (`apply_all`); auto figures have neither — a
/// kind's default IS the setting — so this press is a direct store per ticked kind. It reuses the
/// host's one [`super::apply_row::ApplyPress`] for its open flag and ticks, so it closes with the
/// popup and cannot show over a popup that did not arm it.
fn copy_row<T: FigureSetHost>(
    this: &T,
    id: &'static str,
    cfg: &AutoFiguresCfg,
    p: MoonPalette,
    cx: &mut Context<T>,
) -> Option<AnyElement> {
    let press = this.copy_press().filter(|press| press.open)?;
    let targets = press.targets;
    let source = this.figure_set(cx);
    let entity = cx.entity();
    let mut ticks = h_flex().gap_2().flex_wrap();
    for kind in ChartTabKind::ALL {
        let entity = entity.clone();
        ticks = ticks.child(
            MoonCheckbox::new(SharedString::from(format!("{id}-copy-{kind:?}")))
                .label(t!(kind.locale_key()).to_string())
                .checked(targets.has(kind))
                .on_change(move |checked: &bool, _w, app| {
                    let checked = *checked;
                    entity.update(app, |this, cx| {
                        if let Some(press) = this.copy_press_mut() {
                            press.targets.set(kind, checked);
                        }
                        cx.notify();
                    });
                }),
        );
    }
    let set = {
        let entity = entity.clone();
        let cfg = cfg.clone();
        MoonButton::new(SharedString::from(format!("{id}-copy-set")))
            .label(t!("chart.defaults.set").to_string())
            .variant(MoonButtonVariant::Soft)
            .disabled(!targets.any())
            .on_click(move |_, _w, app| {
                let backend = entity.read(app).figure_backend().clone();
                backend.update(app, |b, bcx| {
                    let mut moved = false;
                    crate::problem_report::work::remember_settings(b, bcx);
                    for kind in ChartTabKind::ALL {
                        if targets.has(kind) && source != kind.into() {
                            moved |= b.layout.copy_auto_figures(kind, cfg.clone());
                        }
                    }
                    crate::problem_report::work::remember_settings(b, bcx);
                    if moved {
                        b.layout_dirty = true;
                        bcx.notify();
                    }
                });
                entity.update(app, |this, cx| {
                    if let Some(press) = this.copy_press_mut() {
                        press.open = false;
                    }
                    cx.notify();
                });
            })
            .render()
    };
    let reset = {
        let entity = entity.clone();
        MoonButton::new(SharedString::from(format!("{id}-copy-reset")))
            .label(t!("chart.defaults.reset").to_string())
            .variant(MoonButtonVariant::Ghost)
            .disabled(!targets.any())
            .on_click(move |_, _w, app| {
                let backend = entity.read(app).figure_backend().clone();
                backend.update(app, |b, bcx| {
                    let mut moved = false;
                    // Main first: see `ChartTabKind::RESET_ORDER`.
                    crate::problem_report::work::remember_settings(b, bcx);
                    for kind in ChartTabKind::RESET_ORDER {
                        if targets.has(kind) {
                            moved |= b.layout.reset_auto_figures_default(kind);
                        }
                    }
                    crate::problem_report::work::remember_settings(b, bcx);
                    if moved {
                        b.layout_dirty = true;
                        bcx.notify();
                    }
                });
                entity.update(app, |this, cx| {
                    if let Some(press) = this.copy_press_mut() {
                        press.open = false;
                    }
                    cx.notify();
                });
            })
            .render()
    };
    Some(
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_size(design::t_caption(cx))
                    .text_color(rgb(p.text_muted))
                    .child(t!("auto_figures.copy_hint").to_string()),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(ticks)
                    .child(h_flex().gap_2().flex_wrap().child(set).child(reset)),
            )
            .into_any_element(),
    )
}

/// Render the popup content, re-derived from the stored configuration on every render.
fn render_popup<T: FigureSetHost>(
    this: &T,
    id: &'static str,
    cfg: AutoFiguresCfg,
    p: MoonPalette,
    cx: &mut Context<T>,
) -> AnyElement {
    let entity = cx.entity();
    let set = this.figure_set(cx);
    let statuses = this.figure_statuses(&cfg.rows, cx);
    let theme = this.figure_theme(cx);
    let picking = set == AutoFigureSet::LevelGrid;
    let header = h_flex()
        .w_full()
        .items_center()
        .child(popup_title(t!("auto_figures.title"), p, cx))
        .when(this.copy_press().is_some(), |header| {
            let entity = entity.clone();
            header.child(popup_apply_all_button(
                SharedString::from(format!("{id}-copy")),
                t!("auto_figures.copy_tip").to_string(),
                move |_, _w, app: &mut App| {
                    entity.update(app, |this, cx| this.arm_copy_press(cx));
                },
            ))
        })
        .child(popup_close_button(
            SharedString::from(format!("{id}-close")),
            {
                let entity = entity.clone();
                move |_, _w, app: &mut App| {
                    entity.update(app, |this, cx| this.show_figure_popup(false, cx));
                }
            },
        ));
    let master = {
        let entity = entity.clone();
        MoonCheckbox::new(SharedString::from(format!("{id}-enabled")))
            .label(t!("auto_figures.enabled").to_string())
            .checked(cfg.enabled)
            .on_change(move |on: &bool, _w, app| {
                let on = *on;
                write_cfg(&entity, app, |c| c.enabled = on);
            })
    };
    // Whether the lines take the mouse only under Ctrl (`AutoFiguresCfg::modifier_only`).
    let modifier_only = {
        let entity = entity.clone();
        MoonCheckbox::new(SharedString::from(format!("{id}-modifier-only")))
            .label(t!("auto_figures.modifier_only").to_string())
            .checked(cfg.modifier_only)
            .on_change(move |on: &bool, _w, app| {
                let on = *on;
                write_cfg(&entity, app, |c| c.modifier_only = on);
            })
    };
    let opacity = {
        let entity = entity.clone();
        let current = nearest(&OPACITY_STEPS, cfg.opacity);
        // The row sits straight in the popup, which is as wide as the row list's frame.
        let seg_w = (f32::from(content_width(set, cx)) - popup_group_inset_px(cx))
            / OPACITY_STEPS.len() as f32;
        seg_row(
            format!("{id}-opacity"),
            t!("auto_figures.opacity").to_string(),
            OPACITY_STEPS
                .iter()
                .enumerate()
                .map(|(ix, v)| (percent_label(*v), ix == current))
                .collect(),
            seg_w,
            p,
            cx,
            move |ix, app| {
                if let Some(v) = OPACITY_STEPS.get(ix) {
                    let v = *v;
                    write_cfg(&entity, app, |c| c.opacity = v);
                }
            },
        )
    };
    let main = t!(ChartTabKind::Main.locale_key());
    let scope = v_flex()
        .w_full()
        .text_size(design::t_caption(cx))
        .text_color(rgb(p.text_muted))
        .child(match set {
            AutoFigureSet::Chart(kind) => {
                t!("auto_figures.for_kind", kind = t!(kind.locale_key())).to_string()
            }
            AutoFigureSet::LevelGrid => t!("auto_figures.for_level_grid").to_string(),
        })
        .when(set.picks_coins(), |scope| {
            scope.child(t!("auto_figures.shared_rows", main = main).to_string())
        });
    let reset = {
        let entity = entity.clone();
        MoonButton::new(SharedString::from(format!("{id}-reset")))
            .label(t!("auto_figures.reset").to_string())
            .when(set.picks_coins(), |button| {
                button.tooltip(
                    t!(if picking {
                        "auto_figures.reset_picking_tip"
                    } else {
                        "auto_figures.reset_chart_tip"
                    })
                    .to_string(),
                )
            })
            .variant(MoonButtonVariant::Ghost)
            .on_click(move |_, _w, app: &mut App| {
                let (backend, set) = {
                    let host = entity.read(app);
                    (host.figure_backend().clone(), host.figure_set(app))
                };
                backend.update(app, |b, bcx| {
                    crate::problem_report::work::remember_settings(b, bcx);
                    if b.layout.reset_auto_figures_of(set) {
                        b.layout_dirty = true;
                        bcx.notify();
                    }
                    crate::problem_report::work::remember_settings(b, bcx);
                });
                entity.update(app, |host, cx| {
                    host.figure_set_written(cx);
                    cx.notify();
                });
            })
            .render()
    };
    let picks = match set.picks_coins() {
        true => format!(" · {PICK_GLYPH} {}", t!("auto_figures.legend.picks")),
        false => String::new(),
    };
    let legend = format!(
        "↑↓ {} · 👁 {}{picks} · {} · × {}",
        t!("auto_figures.legend.order"),
        t!("auto_figures.legend.shown"),
        t!("auto_figures.legend.name"),
        t!("auto_figures.legend.remove"),
    );
    let mut list_group = v_flex().w_full().gap(design::ui_px(cx, 4.0)).child(
        div()
            .w_full()
            .text_size(design::t_caption(cx))
            .text_color(rgb(p.text_muted))
            .child(legend),
    );
    if !cfg.enabled {
        list_group = list_group.child(
            div()
                .w_full()
                .text_size(design::t_caption(cx))
                .text_color(rgb(p.orange))
                .child(t!("auto_figures.off_hint").to_string()),
        );
    }
    list_group = list_group.child(rows::row_list(&entity, set, &cfg, &statuses, &theme, p, cx));
    // Chrome is MoonPopover's; see `popover_contents_do_not_paint_a_second_surface`.
    v_flex()
        .id(SharedString::from(format!("{id}-popup")))
        .w_full()
        .gap(design::ui_px(cx, 8.0))
        .child(header)
        .child(scope)
        // Neither says anything of the Levels tab: its rows are told by their marks, and the lines
        // in its cells never take the mouse.
        .when(!picking, |popup| popup.child(master).child(modifier_only))
        .child(opacity)
        .child(popup_group("af-list", t!("auto_figures.frame_rows")).child(list_group))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .flex_wrap()
                .gap(design::ui_px(cx, 8.0))
                .child(rows::add_row_dropdown(id, &entity, &cfg, cx))
                .child(reset),
        )
        .into_any_element()
}

/// The button the popup hangs under where the chart strip does not draw it, with the strip's icon.
pub(crate) fn auto_figures_button(id: &'static str, tip: String, open: bool) -> AnyElement {
    let (icon, _) =
        strip_button_face(LiteControl::ChartAutoFigures).unwrap_or(("icons/trending-up.svg", ""));
    strip_icon_button(id, icon, tip, open)
}

/// Build the auto-figures popup: a `MoonPopover` anchored to the button that opens it.
///
/// The content is built ONLY while open — `MoonPopover` takes it eagerly, and this sits in a chart
/// host that repaints constantly.
pub(crate) fn auto_figures_popup_host<T: FigureSetHost>(
    this: &T,
    id_prefix: &'static str,
    trigger: impl IntoElement,
    cx: &mut Context<T>,
) -> MoonPopover {
    let open_entity = cx.entity();
    figure_popover(
        this,
        id_prefix,
        trigger,
        this.figure_popup_open(),
        move |open, app| {
            open_entity.update(app, |this, cx| this.report_figure_popup(open, cx));
        },
        cx,
    )
}

/// A chart supplies a placement-checked callback. The screener owns its single trigger directly.
pub(super) fn figure_popover<T: FigureSetHost>(
    this: &T,
    id_prefix: &'static str,
    trigger: impl IntoElement,
    visible: bool,
    report: impl Fn(bool, &mut App) + 'static,
    cx: &mut Context<T>,
) -> MoonPopover {
    let mut popover = MoonPopover::new(SharedString::from(format!("{id_prefix}-popover")))
        .placement(MoonPopoverPlacement::BottomEnd)
        .content_width(f32::from(content_width(this.figure_set(cx), cx)))
        .close_on_content_click(false)
        // The "add" menu is a `MoonDropdown` whose items paint in their OWN deferred layer, so an
        // outside-click dismissal would close the popup before the pick lands — the captions
        // popup's trade (docs-internal/FORK_BUGS.md, the Popover entry). The ✕, the toolbar button
        // and any neighbouring popup button close it instead.
        .overlay_closable(false)
        .open(visible)
        .on_open_change(move |open, _window, app| report(open, app))
        .trigger(trigger);
    if !visible {
        return popover;
    }
    let p = MoonPalette::active(cx);
    let cfg = this.figure_cfg(cx);
    let copy = copy_row(this, id_prefix, &cfg, p, cx);
    popover = popover.content(v_flex().gap_2().children(copy).child(
        crate::problem_report::covers::guarded_layer(render_popup(this, id_prefix, cfg, p, cx)),
    ));
    popover
}
