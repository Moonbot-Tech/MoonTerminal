//! The preview indexes byte offsets into the collector's text instead of composing a second file.
use super::*;
use std::sync::Arc;

/// Width and font size both change when zoom or the available screen changes.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Layout {
    pub(super) width: Pixels,
    pub(super) font: Pixels,
}

impl Layout {
    /// Reserve the same two gutters and sixteen pixel insets as the rendered viewer.
    pub(super) fn new(width: f32, cx: &App) -> Self {
        let files = if width >= 820. {
            (width * 0.24).clamp(290., 432.) + 8.
        } else {
            0.
        };
        Self {
            width: px((width - files - index_width(width) - 8. - 32.)
                .floor()
                .max(1.)),
            font: design::t_body_step_px(cx, -2.),
        }
    }
}

/// On a narrow display the file card also lives in the index.
fn index_width(width: f32) -> f32 {
    if width >= 820. {
        172.
    } else {
        (width * 0.39).min(248.)
    }
}

/// Hold a clicked section until the first visible row moves by hand.
#[derive(Default)]
pub(super) struct Position {
    first: std::cell::Cell<usize>,
    clicked: std::cell::Cell<Option<usize>>,
    jumping: std::cell::Cell<bool>,
}

impl Position {
    /// A clamped jump may leave the preceding section at the top.
    pub(super) fn jump(&self, section: usize, row: usize, scroll: &UniformListScrollHandle) {
        self.clicked.set(Some(section));
        self.jumping.set(true);
        let state = scroll.0.borrow();
        let base = &state.base_handle;
        base.set_offset(point(px(0.), base.offset().y));
        drop(state);
        scroll.scroll_to_item_strict(row, ScrollStrategy::Top);
    }

    /// The first layout after a jump records the actual clamped position.
    pub(super) fn visible(&self, first: usize) -> bool {
        let moved = self.first.replace(first) != first;
        if !self.jumping.replace(false) && moved {
            self.clicked.set(None);
        }
        moved
    }
}

/// Only visible lines allocate text elements, even at the report size ceiling.
pub(super) struct Lines {
    text: Arc<str>,
    pub(super) starts: Arc<[usize]>,
    layout: Layout,
}

impl Lines {
    /// Wrap at character boundaries and preserve the original UTF-8 byte offsets.
    /// Most characters take one mono cell, but e.g. CJK fallback fonts can be wider.
    pub(super) fn new(text: Arc<str>, system: Arc<TextSystem>, layout: Layout) -> Self {
        let system = WindowTextSystem::new(system);
        let mut advances = std::collections::HashMap::new();
        let mut starts = vec![0];
        let mut used = px(0.);
        for (i, ch) in text.char_indices() {
            if ch == '\n' {
                starts.push(i + 1);
                used = px(0.);
                continue;
            }
            if ch == '\r' {
                continue;
            }
            let advance = *advances.entry(ch).or_insert_with(|| {
                let mut buf = [0; 4];
                let s = ch.encode_utf8(&mut buf);
                let run = TextRun {
                    len: s.len(),
                    font: font(design::mono()),
                    ..Default::default()
                };
                system.layout_line(s, layout.font, &[run], None).width
            });
            if used > px(0.) && used + advance > layout.width {
                starts.push(i);
                used = px(0.);
            }
            used += advance;
        }
        Self {
            text,
            starts: starts.into(),
            layout,
        }
    }

    /// The section title may follow a separator on the previous line.
    pub(super) fn row(&self, offset: usize) -> usize {
        self.starts
            .partition_point(|i| *i <= offset)
            .saturating_sub(1)
    }

    /// Separators between byte ranges belong to the preceding section until the next heading.
    pub(super) fn active(
        &self,
        preview: &super::super::model::Preview,
        position: &Position,
    ) -> usize {
        if let Some(selected) = position.clicked.get() {
            return selected;
        }
        let first = position.first.get();
        preview
            .sections
            .partition_point(|s| self.row(s.range.start) <= first)
            .saturating_sub(1)
    }

    /// A single virtual row never contains a hard line break.
    fn list(
        &self,
        scroll: &UniformListScrollHandle,
        position: std::rc::Rc<Position>,
    ) -> impl IntoElement {
        let text = self.text.clone();
        let starts = self.starts.clone();
        let font = self.layout.font;
        uniform_list("report-file", starts.len(), move |range, _, _| {
            range
                .map(|i| {
                    let end = starts.get(i + 1).copied().unwrap_or(text.len());
                    div()
                        .h(px(18.))
                        .whitespace_nowrap()
                        .font_family(design::mono())
                        .text_size(font)
                        .line_height(px(18.))
                        .child(
                            text[starts[i]..end]
                                .trim_end_matches(['\n', '\r'])
                                .to_owned(),
                        )
                })
                .collect()
        })
        .on_visible_range(move |range, w, _| {
            if position.visible(range.start) {
                w.request_animation_frame();
            }
        })
        .track_scroll(scroll)
        .flex_1()
        .min_w_0()
        .h_full()
    }
}

/// Tint the header surface lightly enough to keep the selected text readable in either theme.
pub(super) fn section_colors(p: MoonPalette) -> (u32, u32, u32) {
    let panel = design::u32_to_rgb(p.panel_head);
    let accent = design::u32_to_rgb(p.accent);
    let fill = design::rgb_to_u32(std::array::from_fn(|i| {
        ((u16::from(panel[i]) * 7 + u16::from(accent[i])) / 8) as u8
    }));
    (fill, readable(p.text, fill), readable(p.text_muted, fill))
}

impl Report {
    /// Read down the first column, then the second, including odd core counts.
    pub(super) fn names(&self, d: &Draft, rows: usize, cx: &Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let count = d.cores.len().div_ceil(2);
        let scroll = self.names_scroll.clone();
        // MoonPopover already contributes six pixels around its content.
        div()
            .id("report-names-content")
            .font_family(design::ui_font())
            .text_color(moon(p.text))
            .child(
                row()
                    .mx(px(8.))
                    .mt(px(4.))
                    .justify_between()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t!("problem_report.names").to_string()),
                    )
                    .child(
                        MoonButton::new("report-names-close")
                            .small()
                            .ghost()
                            .tab_stop(true)
                            .icon("icons/close.svg")
                            .on_click(cx.listener(|this, _, w, cx| this.dismiss(w, cx)))
                            .render(),
                    ),
            )
            .child(
                div()
                    .id("report-core-list")
                    .mx(px(8.))
                    .mb(px(4.))
                    .debug_selector(|| "report-core-list".into())
                    .h(px(26. * count.min(rows) as f32))
                    .track_scroll(&scroll)
                    .overflow_y_scroll()
                    .on_scroll_wheel(move |event, window, cx| {
                        let delta = f32::from(event.delta.pixel_delta(px(26.)).y);
                        if delta == 0. {
                            return;
                        }
                        let step = (delta.abs() / 26.).round().max(1.) * delta.signum();
                        let y = (scroll.offset().y + px(step * 26.))
                            .clamp(-scroll.max_offset().y, px(0.));
                        scroll.set_offset(point(px(0.), y));
                        window.refresh();
                        cx.stop_propagation();
                    })
                    .min_h_0()
                    .children((0..count).map(|row_index| {
                        row().gap(px(22.)).h(px(26.)).children(
                            [row_index, row_index + count].into_iter().map(|i| {
                                let cell = row()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(10.))
                                    .border_b_1()
                                    .border_color(moon(p.row_line));
                                if let Some(core) = d.cores.get(i) {
                                    let name = crate::display_text::flatten_lines(&core.name);
                                    cell.child(
                                        div()
                                            .flex_none()
                                            .text_color(moon(readable(p.text_muted, p.shell_high)))
                                            .child(core.uid.to_string()),
                                    )
                                    .child(
                                        div()
                                            .id(("report-name", i))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(moon(p.text))
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(name.clone())
                                            .tooltip(crate::panels::common::tooltip_face(
                                                name,
                                                false,
                                                Some(420.),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_color(moon(readable(p.text_muted, p.shell_high)))
                                            .child(crate::display_text::flatten_lines(
                                                &core.exchange,
                                            )),
                                    )
                                } else {
                                    cell
                                }
                            }),
                        )
                    })),
            )
    }

    /// Show the outgoing pictures and a live outline while later logs are pending.
    pub(super) fn preview(&mut self, d: &Draft, width: f32, cx: &Context<Self>) -> AnyElement {
        let p = MoonPalette::active(cx);
        let wide = width >= 820.;
        let nav_width = index_width(width);
        let layout = Layout::new(width, cx);
        let mut files = div()
            .id("report-attachments")
            .w(px((width * 0.24).clamp(290., 432.)))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p(px(12.))
            .bg(moon(p.card));
        let mut nav = div()
            .id("report-index")
            .w(px(nav_width))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p(px(8.))
            .bg(moon(p.panel_head));
        let mut stack = div().w_full();
        for (i, &shot) in d.included.iter().enumerate() {
            let Some(image) = attachments::picture(d, shot) else {
                stack = stack.child(div().h(px(104.)).child(moon_ui::MoonSpinner::new()));
                continue;
            };
            stack = stack.child(
                div()
                    .id(("report-png", i))
                    .tab_index(0)
                    .cursor_pointer()
                    // Block layout raises an image's height to match its intrinsic ratio
                    // before Contain runs. Flex gives it the exact row bounds, as in the editor.
                    .flex()
                    .h(px(if wide { 164. } else { 104. }))
                    .mb(px(6.))
                    .child(image)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.layer(Layer::PreviewPicture(shot), w, cx)
                    }))
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space")
                            && !event.is_held
                        {
                            this.layer(Layer::PreviewPicture(shot), w, cx);
                            cx.stop_propagation();
                        }
                    })),
            );
        }
        let Some(preview) = d.preview.as_ref() else {
            return row()
                .flex_1()
                .min_h_0()
                .child(files.child(stack))
                .child(t!("problem_report.preparing").to_string())
                .into_any_element();
        };
        stack = stack.child(
            div()
                .id("report-file-card")
                .debug_selector(|| "report-file-card".into())
                .tab_index(0)
                .cursor_pointer()
                .rounded(px(7.))
                .p(px(8.))
                .bg(moon(p.shell_high))
                .child(
                    row()
                        .gap(px(8.))
                        .child(
                            div()
                                .size(px(40.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .bg(moon(p.panel_head))
                                .text_color(moon(p.text))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("TXT"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(preview.file_name.to_string()),
                                )
                                .child(footer::file_size(preview.text.len())),
                        ),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.position.jump(0, 0, &this.scroll);
                    cx.notify();
                })),
        );
        #[cfg(test)]
        let stack = stack.on_children_prepainted(super::tests::thumbnails::record_boxes);
        if wide {
            files = files.child(stack);
        } else {
            nav = nav.child(stack);
        }
        nav = nav.child(
            div()
                .my(px(8.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(t!("problem_report.in_file").to_string()),
        );
        let Some(lines) = self
            .lines
            .as_ref()
            .filter(|l| Arc::ptr_eq(&l.text, &preview.text) && l.layout == layout)
        else {
            if self
                .indexing
                .as_ref()
                .is_none_or(|(text, old, _)| !Arc::ptr_eq(text, &preview.text) || *old != layout)
            {
                let text = preview.text.clone();
                let system = cx.text_system().clone();
                let task = cx.spawn(async move |view, cx| {
                    let lines = cx
                        .background_executor()
                        .spawn(async move { Lines::new(text, system, layout) })
                        .await;
                    let _ = view.update(cx, |this, cx| {
                        this.position = Default::default();
                        this.lines = Some(lines);
                        cx.notify();
                    });
                });
                self.indexing = Some((preview.text.clone(), layout, task));
            }
            return row()
                .flex_1()
                .when(wide, |r| r.child(files))
                .child(nav)
                .child(t!("problem_report.preparing").to_string())
                .into_any_element();
        };
        let active = lines.active(preview, &self.position);
        for (i, section) in preview.sections.iter().enumerate() {
            let index = lines.row(section.range.start);
            let size = footer::section_size(section.range.len());
            let room = nav_width
                - 36.
                - design::ui_text_width_zoomed(cx, &size, design::BODY_TEXT - 2., 400., false);
            let (short, _) = design::fit_text(&section.title, room.max(16.), |s| {
                design::ui_text_width_zoomed(cx, s, design::BODY_TEXT - 1., 500., false)
            });
            let (fill, ink, muted) = if i == active {
                section_colors(p)
            } else {
                (
                    p.panel_head,
                    readable(p.text, p.panel_head),
                    readable(p.text_muted, p.panel_head),
                )
            };
            nav = nav.child(
                div()
                    .id(("report-section", i))
                    .tab_index(0)
                    .cursor_pointer()
                    .h(px(28.))
                    .w_full()
                    .rounded(px(5.))
                    .focus_visible(|r| r.border_1().border_color(moon(p.accent)))
                    .tooltip(crate::panels::common::tooltip_face(
                        section.title.clone(),
                        false,
                        Some(420.),
                    ))
                    .when(i == active, |r| {
                        r.debug_selector(|| "report-active-section".into())
                    })
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space")
                            && !event.is_held
                        {
                            this.position.jump(i, index, &this.scroll);
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        moon_ui::MoonListItem::new(("report-index-row", i))
                            .w_full()
                            .h_full()
                            .py_0()
                            .px(px(6.))
                            .rounded(px(5.))
                            .bg(moon(fill))
                            .child(
                                row()
                                    .w_full()
                                    .gap(px(4.))
                                    .whitespace_nowrap()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(moon(ink))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_size(design::t_body_step_px(cx, -1.))
                                            .child(short),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(moon(muted))
                                            .text_size(design::t_body_step_px(cx, -2.))
                                            .child(size),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.position.jump(i, index, &this.scroll);
                                cx.notify();
                            })),
                    ),
            );
        }
        for (i, source) in preview.pending.iter().enumerate() {
            let label = t!("problem_report.pending", source = source_name(*source)).to_string();
            nav = nav.child(
                div()
                    .id(("report-pending", i))
                    .text_size(design::t_body_step_px(cx, -2.))
                    .text_color(moon(readable(p.text_muted, p.panel_head)))
                    .truncate()
                    .tooltip(crate::panels::common::tooltip_face(
                        label.clone(),
                        false,
                        Some(420.),
                    ))
                    .child(label),
            );
        }
        row()
            .flex_1()
            .min_h_0()
            .gap(px(8.))
            .when(wide, |r| r.child(files))
            .child(nav)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p(px(16.))
                    .bg(moon(p.card))
                    .child(lines.list(&self.scroll, self.position.clone())),
            )
            .into_any_element()
    }
}
