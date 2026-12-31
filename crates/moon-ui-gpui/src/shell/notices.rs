//! Two independent messages share a measured space in the visible workspace.

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::paths;
use moon_core::config::presets::{
    Axis, PresetMode, PresetName, PresetNode as Node,
    allocate::native_lengths,
    drafts::KeptDraft,
    ids::{BlockKind, kind_of},
    mode_default, user,
};
use moon_ui::{MoonPalette, h_flex, v_flex};
use std::{cell::Cell, time::Duration};

use super::{
    Shell,
    editor::session::{self, Entry, label, native_root, reserved},
};
use crate::design;
use rust_i18n::t;

/// The timer owns exactly one undo opportunity in this window.
pub(super) enum Undo {
    Library(session::SharedUndo),
    Reset(u64),
    Delete(Box<user::Removed>, bool),
    Cancel(KeptDraft),
}

/// Both independent timers and the measured anchor belong to one window.
#[derive(Default)]
pub(super) struct Notices {
    pub(super) message: Option<String>,
    pub(super) undo: Option<Undo>,
    timer: Option<Task<()>>,
    pub(super) info: Option<String>,
    info_timer: Option<Task<()>>,
    anchor: Cell<Option<Anchor>>,
}

/// The visible chart can change through a dock event even at the same measured extent.
#[derive(Clone, Copy)]
struct Anchor {
    extent: [f32; 4],
    need: [f32; 2],
    volume: f32,
    point: Option<[f32; 3]>,
}

impl Notices {
    /// A topology or active-tab event invalidates both successful and unsuccessful searches.
    pub(super) fn dock_changed(&self) {
        self.anchor.set(None);
    }

    /// Avoid dumping the entire dock on every frame of a long-lived resume notice.
    fn anchor(
        &self,
        extent: [f32; 4],
        need: [f32; 2],
        volume: f32,
        compute: impl FnOnce() -> Option<[f32; 3]>,
    ) -> Option<[f32; 3]> {
        if let Some(old) = self.anchor.get()
            && old.extent == extent
            && old.need == need
            && old.volume == volume
        {
            return old.point;
        }
        let point = compute();
        self.anchor.set(Some(Anchor {
            extent,
            need,
            volume,
            point,
        }));
        point
    }
}

/// Keep ordinary undo silent and report the exact name when a collision changed it.
pub(super) fn restore_notice(
    original: &PresetName,
    restored: &PresetName,
    switch_failed: bool,
) -> Option<String> {
    if switch_failed {
        Some(t!("presets.restored_only", name = label(restored)).to_string())
    } else if original != restored {
        Some(t!("presets.restored_as", name = label(restored)).to_string())
    } else {
        None
    }
}

impl Shell {
    /// Cancellation is undoable only while this independent timer still owns the draft.
    pub(in crate::shell) fn offer_cancelled(&mut self, item: KeptDraft, cx: &mut Context<Self>) {
        self.show_notice(
            t!("presets.cancelled").to_string(),
            Some(Undo::Cancel(item)),
            cx,
        );
    }

    /// Share the same notification surface for partial apply and import.
    pub(in crate::shell) fn picker_notice(&mut self, text: String, cx: &mut Context<Self>) {
        // Keep the original Undo action and deadline when a file arrives during its lifetime.
        self.preset_picker_open = false;
        self.picker.close_editor();
        self.inform(text, cx);
    }

    /// An import can replace the information without closing the list or extending the undo timer.
    pub(super) fn inform(&mut self, text: String, cx: &mut Context<Self>) {
        self.picker.notices.info = Some(text);
        self.picker.notices.info_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = this.update(cx, |this, cx| {
                this.picker.notices.info = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Replacing the task cancels the previous expiry so an older message cannot dismiss a new one.
    pub(super) fn show_notice(&mut self, text: String, undo: Option<Undo>, cx: &mut Context<Self>) {
        self.preset_picker_open = false;
        self.picker.close_editor();
        self.picker.notices.message = Some(text);
        self.picker.notices.undo = undo;
        self.picker.notices.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = this.update(cx, |this, cx| {
                this.picker.notices.message = None;
                this.picker.notices.undo = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// A later selection or changed mode wins over the previous delete's fallback.
    pub(super) fn undo_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(undo) = self.picker.notices.undo.take() else {
            return;
        };
        if !matches!(undo, Undo::Cancel(_))
            && self.preset_blocked(self.applied_workspace_mode.into(), cx)
        {
            self.picker.notices.undo = Some(undo);
            self.picker_notice(t!("presets.finish_edit").to_string(), cx);
            return;
        }
        let done = match &undo {
            Undo::Library(change) => change.submit(self, cx),
            Undo::Cancel(item) => session::restore(self, item, window, cx),
            Undo::Reset(generation) => self.undo_preset_reset(*generation, window, cx),
            Undo::Delete(removed, selected) => {
                let mode = removed.preset.mode;
                let b = self.backend.read(cx);
                let switch = *selected
                    && PresetMode::from(self.applied_workspace_mode) == mode
                    && b.presets.active(&self.group, mode) == mode_default(mode);

                let restored = self.backend.update(cx, |b, app| {
                    if !b.presets_writable
                        || !b.persist_allowed
                        || !b.persistence.borrow().catalogue_ready()
                    {
                        return None;
                    }
                    let names = reserved(&b.presets, mode);
                    crate::problem_report::work::remember_settings(b, app);
                    let restored = b
                        .presets
                        .restore_user_with_names(&paths::user_presets_dir(), removed, &names)
                        .ok()?;
                    crate::problem_report::work::remember_settings(b, app);
                    b.presets_dirty = true;
                    app.notify();
                    Some(restored)
                });
                if let Some((id, name)) = &restored {
                    let failed = switch && !self.switch_preset(mode, id, window, cx);
                    if let Some(text) = restore_notice(&removed.preset.name, name, failed) {
                        self.picker_notice(text, cx);
                    }
                }
                restored.is_some()
            }
        };
        if done {
            self.picker.notices.message = None;
        } else if matches!(undo, Undo::Cancel(_)) {
            // A newer record owns the slot. Keep the original Undo and its deadline.
            self.picker.notices.undo = Some(undo);
        } else if matches!(undo, Undo::Delete(..) | Undo::Library(_)) {
            self.picker.notices.undo = Some(undo);
            self.picker_notice(t!("presets.write_error").to_string(), cx);
        } else {
            self.picker.notices.message = None;
        }
        cx.notify();
    }

    /// Place the active action above a visible chart, independent of popup scrolling.
    pub(in crate::shell) fn preset_toast(
        &self,
        p: MoonPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let undo_valid = match &self.picker.notices.undo {
            Some(Undo::Library(change)) => change.current(&self.backend.read(cx).presets),
            Some(Undo::Reset(generation)) => self
                .backend
                .read(cx)
                .presets
                .undo
                .as_ref()
                .is_some_and(|u| u.generation == *generation && u.group == self.group),
            Some(Undo::Delete(..) | Undo::Cancel(_)) => true,
            None => false,
        };
        if self.editing.is_some() {
            return None;
        }
        let message = self.picker.notices.message.as_ref().filter(|_| undo_valid);
        let interrupted = session::interrupted(self, self.backend.read(cx));
        let action = if let Some(text) = message {
            let caption = if matches!(self.picker.notices.undo, Some(Undo::Cancel(_))) {
                t!("presets.restore")
            } else {
                t!("presets.undo")
            };
            Some((
                text.clone(),
                link("preset-undo", caption.to_string())
                    .on_click(cx.listener(|this, _, w, c| this.undo_picker(w, c)))
                    .into_any_element(),
            ))
        } else if let Some(item) = interrupted {
            let name = if matches!(item.preset().name, PresetName::Key(_)) {
                label(&item.preset().name)
            } else {
                item.name.clone()
            };
            Some((
                t!("presets.unfinished", name = name).to_string(),
                link("preset-resume", t!("presets.resume").to_string())
                    .on_click(cx.listener(|this, _, w, c| session::open(this, Entry::Resume, w, c)))
                    .into_any_element(),
            ))
        } else {
            None
        };
        if action.is_none() && self.picker.notices.info.is_none() {
            return None;
        }
        Some(overlay(
            self,
            self.picker.notices.info.as_deref(),
            action,
            p,
            cx,
        ))
    }
}

/// An action stays reachable by keyboard even when a long name needs an ellipsis.
fn link(id: &'static str, text: String) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .tab_index(0)
        .cursor_pointer()
        .flex_none()
        .underline()
        .font_weight(FontWeight::BOLD)
        .child(text)
}

/// Inspect only the front tab of each live strip. Reserve the bottom band for volume and time.
fn space(node: &Node, rect: [f32; 4], gap: f32, need: [f32; 2], volume: f32) -> Option<[f32; 3]> {
    let [x, y, w, h] = rect;
    if w < need[0] || h < need[1] {
        return None;
    }
    let chart = match node {
        Node::Empty => false,
        Node::Panel { name, .. } if kind_of(name) == Some(BlockKind::Chart) => true,
        Node::Tabs { panels, active }
            if active
                .as_ref()
                .or_else(|| panels.first())
                .is_some_and(|n| kind_of(n) == Some(BlockKind::Chart)) =>
        {
            true
        }
        Node::Split { axis, children, .. } => {
            let d = usize::from(*axis == Axis::Vertical);
            let bases = children.iter().map(|(_, size)| *size).collect::<Vec<_>>();
            let mut child = rect;
            return children
                .iter()
                .zip(native_lengths(&bases, rect[d + 2], gap))
                .filter_map(|((node, _), length)| {
                    child[d + 2] = length;
                    let hit = space(node, child, gap, need, volume);
                    child[d] += length + gap;
                    hit
                })
                .max_by(|a, b| a[2].total_cmp(&b[2]));
        }
        _ => return None,
    };
    let usable = if chart {
        h * (1. - volume.clamp(0., 0.5))
    } else {
        h
    };
    (usable >= need[1]).then_some([x, y + usable, w])
}

/// Read only the published front panes. A numbered tab or a volume edit can change the usable
/// plot without a dock event. Before the first chart frame, reserve the largest requested band.
fn chart_space(
    shell: &Shell,
    extent: [f32; 4],
    need: [f32; 2],
    viewport: Bounds<Pixels>,
    cx: &App,
) -> Option<[f32; 3]> {
    let b = shell.backend.read(cx);
    let mut reserve = 0_f32;
    let plots = b
        .preset_charts
        .get(&shell.group)
        .into_iter()
        .flat_map(|hosts| hosts.panes_in(Some(shell.window_handle.window_id())));
    let best = plots
        .filter_map(|chart| {
            let panel = chart.pane.upgrade()?;
            let pane = panel.read(cx);
            let cfg = pane.effective_chart_graphics(cx);
            let fraction = if moon_chart::volume_bars::volume_band_on(
                cfg.candle_volume_style,
                cfg.candle_volume_sides,
            ) {
                cfg.candle_volume_height
            } else {
                0.
            };
            reserve = reserve.max(fraction);
            let plot = pane.plot_in_window()?;
            let [x, y, w, h] = extent;
            let left = plot.left().as_f32().max(x);
            let right = plot.right().as_f32().min(x + w);
            let top = plot.top().max(viewport.top()).as_f32().max(y);
            // Compute the band on the whole plot before clipping a vertically scrolled workspace.
            let floor = plot.bottom() - plot.size.height * fraction;
            let bottom = floor.min(viewport.bottom()).as_f32().min(y + h);
            (right - left >= need[0] && bottom - top >= need[1]).then_some([
                left,
                bottom,
                right - left,
            ])
        })
        .max_by(|a, b| a[2].total_cmp(&b[2]));
    best.or_else(|| {
        shell.picker.notices.anchor(extent, need, reserve, || {
            let (tree, gap) = shell.preset_pixels(cx);
            space(&native_root(tree), extent, gap, need, reserve)
        })
    })
}

/// Reserve space for the wrapping command list before choosing a chart anchor.
fn overlay(
    shell: &Shell,
    info: Option<&str>,
    action: Option<(String, AnyElement)>,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    // Both workspace modes put the measured host at the right edge, below the toolbar.
    // Subtracting its actual width accounts for the fitted rail and its divider in AUTO.
    let dock = shell.dock_extent.get();
    let viewport = shell.workspace_scroll.bounds();
    let scale = design::ui_value(cx, 1.);
    let pad = 12. * scale;
    let (text, button) = action.unzip();
    let lines = if info.is_some() && text.is_some() {
        2.
    } else {
        1.
    };
    let action = text.as_deref().zip(button);
    if dock.width <= px(0.) || dock.height <= px(0.) || viewport.is_empty() {
        return notices(info, action, p, cx);
    }
    let extent = [
        f32::from(viewport.right() - dock.width).max(0.),
        f32::from(viewport.top() + shell.workspace_scroll.offset().y) + design::toolbar_height(cx),
        dock.width.into(),
        dock.height.into(),
    ];
    let line_height = f32::from(design::t_body(cx)) * 1.5;
    let mut height = lines * (line_height + 21. * scale);
    let mut min_width = design::font_w(cx, 210.);
    if let Some((_, commands)) = info.and_then(|s| s.split_once('\n')) {
        min_width = extent[2].min(460. * scale + 2. * pad);
        let room = (min_width - 2. * pad - 22. * scale).max(1.);
        let mut used = 0.;
        height += line_height;
        for word in commands.split_inclusive(' ') {
            let width = design::ui_body_text_width(cx, word, 400.).ceil();
            if used + width > room {
                height += line_height;
                used = 0.;
            }
            used += width;
        }
    }
    let need = [min_width, height + 2. * pad];
    let anchor = chart_space(shell, extent, need, viewport, cx);
    let [left, below, width] = anchor.unwrap_or([extent[0], extent[1] + extent[3], extent[2]]);
    let status = f32::from(viewport.bottom());
    let bottom = (status - below + pad)
        .max(36. * scale)
        .min((f32::from(viewport.size.height) - height - pad).max(0.));
    column(info, action, p, cx)
        .left(px(left + pad))
        .bottom(px(bottom))
        .max_w(px((width - 2. * pad).clamp(0., 460. * scale)))
        .right(px(pad))
        .into_any_element()
}

/// Only the summary can elide. A trading disclosure starts on its own line and wraps in full.
fn column(info: Option<&str>, action: Option<(&str, AnyElement)>, p: MoonPalette, cx: &App) -> Div {
    let line =
        |id: &'static str, text: &str| {
            let (summary, commands) = text
                .split_once('\n')
                .map_or((text, None), |(s, c)| (s, Some(c)));
            h_flex()
                .id(id)
                .debug_selector(move || id.into())
                .occlude()
                .max_w_full()
                .rounded(design::ui_px(cx, 6.))
                .bg(rgb(p.text))
                .text_color(rgb(p.panel))
                .font_family(design::ui_font())
                .text_size(design::t_body(cx))
                .px(design::ui_px(cx, 11.))
                .py(design::ui_px(cx, 7.))
                .gap(design::ui_px(cx, 12.))
                .tooltip(crate::panels::common::text_tooltip(text.to_owned()))
                .child(
                    v_flex()
                        .min_w_0()
                        .child(div().truncate().child(
                            crate::problem_report::covers::covered_whole(summary.to_owned()),
                        ))
                        .when_some(commands, |d, list| {
                            d.child(
                                div()
                                    .whitespace_normal()
                                    .debug_selector(|| "preset-trading-commands".into())
                                    .child(crate::problem_report::covers::covered_whole(
                                        list.to_owned(),
                                    )),
                            )
                        }),
                )
        };
    v_flex()
        .absolute()
        .items_start()
        .gap(design::ui_px(cx, 7.))
        .when_some(info, |el, text| el.child(line("preset-info", text)))
        .when_some(action, |el, (text, link)| {
            el.child(line("preset-notice", text).child(link))
        })
}

/// Before the first measured frame, reserve room for the status bar and both side margins.
pub(super) fn notices(
    info: Option<&str>,
    action: Option<(&str, AnyElement)>,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    column(info, action, p, cx)
        .left(design::ui_px(cx, 12.))
        .right(design::ui_px(cx, 12.))
        .bottom(design::ui_px(cx, 36.))
        .max_w(design::ui_px(cx, 460.))
        .into_any_element()
}

#[cfg(test)]
mod tests;
