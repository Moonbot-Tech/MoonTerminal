//! Secondary window frame and the input listeners surrounding its dock.

use super::*;
use crate::{design, problem_report::covers, window::input_hook::window_mouse_hook};
use gpui::prelude::FluentBuilder;
use moon_core::config::presets::edit::windows::WINDOW_HEADER;
use moon_ui::{MoonPalette, MoonWindowFrame, MoonWindowFrameControls, h_flex, v_flex};

/// Keep the measured workspace and the editor's pointer shield below the title.
pub(super) fn header_height(cx: &App) -> Pixels {
    design::ui_px(cx, WINDOW_HEADER)
}

impl Render for PresetHost {
    /// Reserve transparent space for native charts. Capture activity even above consuming widgets.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let backend = self.backend.read(cx);
        let (caption, core) =
            if let Some(live) = backend.preset_windows.live.get(&self.handle.window_id()) {
                let (caption, owner) = title_parts(backend, &self.group, &live.item);
                let next = format!("{caption} · {owner}");
                if self.title != next {
                    self.title = next;
                    if !cfg!(target_os = "macos") {
                        window.set_window_title(&self.title);
                    }
                }
                (caption, owner.core)
            } else {
                (String::new(), None)
            };
        let has_core = core.is_some();
        let identity = core.unwrap_or_else(|| self.group.clone());
        let edit_frame = gate::frame(backend, window);
        let height = header_height(cx);
        let palette = MoonPalette::active(cx);
        let frame = MoonWindowFrame::detached_panel("preset-title", 0.)
            .controls(MoonWindowFrameControls::MinimizeMaximizeClose)
            .header_height(WINDOW_HEADER)
            .show_controls(design::show_custom_window_controls());
        let header = h_flex()
            .h(height)
            .w_full()
            .flex_none()
            .items_center()
            .pl(design::ui_px(cx, design::titlebar_leading_inset()))
            .pr(design::ui_px(cx, 6.))
            .gap(design::ui_px(cx, 8.))
            .border_b_1()
            .border_color(rgb(palette.border))
            .when(!design::is_facet(cx), |bar| bar.bg(rgb(palette.shell_high)))
            .child(covers::covered_name(
                covers::Alias::Group,
                gate::mark(
                    frame
                        .brand_cluster(cx)
                        .debug_selector(|| "edit-title".into())
                        .h_full()
                        .flex_1()
                        .min_w_0()
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .text_size(design::t_caption(cx))
                                .text_color(rgb(palette.text_soft))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .debug_selector(|| "preset-window-caption".into())
                                        .child(caption),
                                )
                                .when(has_core, |d| {
                                    d.child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(format!(" · {} · ", self.group)),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .max_w_full()
                                        .truncate()
                                        .debug_selector(|| "preset-window-owner".into())
                                        .text_color(rgb(palette.text))
                                        .child(identity),
                                ),
                        ),
                    &edit_frame,
                ),
            ))
            .when(design::show_custom_window_controls(), |bar| {
                bar.child(gate::mark(
                    frame
                        .visual_controls(cx)
                        .debug_selector(|| "window-controls".into()),
                    &edit_frame,
                ))
            });
        let weak = cx.entity().downgrade();
        let activity =
            window_mouse_hook(move |_: &MouseMoveEvent, phase, window: &mut Window, cx| {
                if phase == DispatchPhase::Capture && window.is_window_active() {
                    let _ = weak.update(cx, |this, cx| this.activity(cx));
                }
            });
        let weak = cx.entity().downgrade();
        let interrupt = window_mouse_hook(move |_: &MouseDownEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                let _ = weak.update(cx, |this, cx| {
                    this.activity(cx);
                    this.modifier_watch.interrupt();
                });
            }
        });
        hotkeys::restore_root_focus(&self.focus, window, cx);
        v_flex()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .font_family(design::mono())
            .text_color(rgb(palette.text))
            .text_size(design::t_body(cx))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| this.key(event, w, cx)))
            .on_modifiers_changed(
                cx.listener(|this, event: &ModifiersChangedEvent, w, cx| {
                    this.modifier(event, w, cx)
                }),
            )
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                hotkeys::trace_key_arrived(event);
                this.modifier_watch.interrupt();
            }))
            .capture_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                gate::release_key(&this.backend, &event.keystroke.key, cx);
                if this.accepts_input(cx) {
                    hotkeys::release_cancel_key(&this.backend, &event.keystroke, cx);
                }
            }))
            .child(gate::capture(&self.backend, &self.group))
            .child(header)
            .child(
                div()
                    .debug_selector(|| "preset-window-dock".into())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(self.dock.area.clone()),
            )
            .child(activity)
            .child(interrupt)
            .child(crate::panels::chart::watch_presses(&self.backend))
            .child(gate::finish_release(&self.backend))
            .children(gate::shield(self.backend.read(cx), window, height))
            .children(covers::host_stamp(
                &self.backend,
                covers::Host::Group(&self.dock.area),
                window,
                cx,
            ))
    }
}
