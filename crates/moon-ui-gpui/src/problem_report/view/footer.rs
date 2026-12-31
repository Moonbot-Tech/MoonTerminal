//! Fixed-height action row shared by every stage of a report.
use super::*;

/// Show only the generated report number and basename. The parent can contain a login.
pub(super) fn location(d: &Draft) -> Option<String> {
    let (number, path) = d.saved.as_ref()?;
    Some(format!(
        "…/{number}/{}",
        path.file_name()?.to_string_lossy()
    ))
}

/// Explorer expands the profile variable, while Unix file managers accept the home shorthand.
pub(super) fn portable_path(
    path: &std::path::Path,
    home: Option<&std::path::Path>,
    platform: Platform,
) -> String {
    if let Some(tail) = home.and_then(|home| path.strip_prefix(home).ok()) {
        if platform == Platform::Windows {
            return format!(
                r"%USERPROFILE%\{}",
                tail.to_string_lossy().replace('/', "\\")
            );
        }
        return format!(
            "~/{}",
            tail.to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/")
        );
    }
    path.to_string_lossy().into_owned()
}

/// Decimal punctuation follows the interface locale, including in the outgoing viewer.
pub(super) fn size_text(bytes: usize) -> String {
    let mut size = format!("{:.1}", bytes as f64 / 1_000_000.);
    if !matches!(rust_i18n::locale().as_ref(), "en" | "zh") {
        size = size.replace('.', ",");
    }
    t!("common.size_mb", value = size).to_string()
}

/// A section smaller than a kilobyte retains its exact byte count.
pub(super) fn section_size(bytes: usize) -> String {
    if bytes < 1_000 {
        t!("problem_report.bytes", count = bytes).to_string()
    } else {
        file_size(bytes)
    }
}

/// Use a nonzero kilobyte count even for a short nonempty report.
pub(super) fn file_size(bytes: usize) -> String {
    if bytes < 1_000_000 {
        t!("common.size_kb", value = bytes.div_ceil(1_000)).to_string()
    } else {
        size_text(bytes)
    }
}

/// Compute the transfer size from the bytes used by the preview.
pub(super) fn contents(d: &Draft) -> String {
    let n = d.included.len();
    let label = match n {
        0 => t!("problem_report.file"),
        1 => t!("problem_report.pair"),
        _ => t!(
            &crate::display_text::plural_key("problem_report.multiple", n as u64),
            count = n
        ),
    };
    if d.outcome == Outcome::Copied {
        return match n {
            0 => t!("problem_report.chat_file"),
            1 => t!("problem_report.chat_pair"),
            _ => t!("problem_report.chat_many", count = n),
        }
        .to_string();
    }
    let bytes = d.preview.as_ref().map_or(0, |p| p.text.len())
        + d.offers
            .iter()
            .filter(|o| d.included.contains(&o.shot))
            .filter_map(|o| o.picture.as_ref().ok()?.as_ref())
            .map(|p| p.png.len())
            .sum::<usize>();
    format!("{label}, {}", file_size(bytes))
}

/// Reserve as many monospaced digits as the total needs so the label never moves.
pub(super) fn copy_count(d: &Draft) -> Option<String> {
    let preview = d.preview.as_ref().filter(|v| v.cores_total > 0)?;
    let total = preview.cores_total;
    let done = format!(
        "{:>width$}",
        preview.cores_done,
        width = total.to_string().len()
    );
    Some(t!("problem_report.progress", done = done, total = total).to_string())
}

/// Every outcome is described separately so a failed copy never reads as a busy clipboard.
pub(super) fn status_text(d: &Draft, linux: bool) -> String {
    match d.outcome {
        Outcome::Full => t!("problem_report.full").to_string(),
        Outcome::Failed | Outcome::Incomplete => t!("problem_report.failed").to_string(),
        Outcome::Refused => t!("problem_report.refused").to_string(),
        Outcome::Busy => t!("problem_report.busy").to_string(),
        Outcome::NoFolder => t!("problem_report.folder_failed").to_string(),
        Outcome::Copied => t!("problem_report.copied").to_string(),
        _ if d.stage == Stage::Wait && !linux => String::new(),
        _ if d.stage != Stage::Ready => match d.preview.as_ref() {
            Some(v) if v.cores_total > 0 => t!(
                "problem_report.collect",
                done = v.cores_done,
                total = v.cores_total
            )
            .to_string(),
            _ => t!("problem_report.preparing").to_string(),
        },
        _ if linux => t!("problem_report.drag").to_string(),
        _ => contents(d),
    }
}

impl Report {
    /// One press queues the copy during collection. Loading blocks further activation
    /// without applying the disabled palette to the progress label.
    pub(super) fn footer(&self, d: &Draft, width: f32, cx: &Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let linux = self.platform == Platform::Linux;
        let waiting = d.stage == Stage::Wait;
        let narrow = width < 490.;
        let mut bar = row()
            .h(px(if narrow { 104. } else { 62. }))
            .flex_none()
            .px(px(20.))
            .gap(px(if narrow { 4. } else { 12. }))
            .when(narrow, |r| r.flex_col().items_end().py(px(6.)))
            .bg(moon(p.panel_head))
            .border_t_1()
            .border_color(moon(p.border_soft))
            .debug_selector(|| "report-footer".into());
        let mut status = row()
            .when(narrow, |r| r.w_full())
            .flex_1()
            .min_w_0()
            .gap(px(9.))
            .text_color(moon(readable(p.text_muted, p.panel_head)))
            .debug_selector(|| "report-status".into());
        if d.stage != Stage::Ready && (!waiting || linux) {
            status = status.child(moon_ui::MoonSpinner::new());
        }
        if d.outcome == Outcome::Copied {
            let key = if self.platform == Platform::Mac {
                "⌘V"
            } else {
                "Ctrl+V"
            };
            status = status
                .child(
                    svg()
                        .path("icons/circle-check.svg")
                        .size(px(20.))
                        .flex_none()
                        .text_color(moon(p.green_text)),
                )
                .child(
                    div()
                        .min_w_0()
                        .child(
                            row()
                                .gap(px(5.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(moon(p.text))
                                .text_size(design::t_body_step_px(cx, 1.))
                                .line_height(px(20.))
                                .debug_selector(|| "report-paste".into())
                                .child(status_text(d, linux))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(design::mono())
                                        .text_size(design::t_body_step_px(cx, -1.))
                                        .px(px(7.))
                                        .bg(moon(p.card))
                                        .font_weight(FontWeight::MEDIUM)
                                        .border_1()
                                        .border_color(moon(p.border_hover))
                                        .rounded(px(5.))
                                        .child(key),
                                ),
                        )
                        .child(
                            div()
                                .text_size(design::t_body_step_px(cx, -2.))
                                .line_height(px(16.))
                                .child(contents(d)),
                        ),
                );
            return bar.child(status).child(
                div()
                    .flex_none()
                    .debug_selector(|| "report-action".into())
                    .child(
                        link("report-folder", t!("backtest_files.show").to_string(), cx)
                            .padding_x(0.)
                            .on_click(cx.listener(|this, _, _, cx| this.reveal(cx)))
                            .render(),
                    ),
            );
        }
        let text = status_text(d, linux);
        if d.outcome == Outcome::Refused && !d.folder_failed {
            // The folder action must not squeeze a translated explanation into five lines.
            status = status
                .flex_col()
                .items_start()
                .gap_0()
                .child(div().w_full().child(text))
                .child(
                    link(
                        "report-saved-folder",
                        t!("backtest_files.show").to_string(),
                        cx,
                    )
                    .padding_x(0.)
                    .on_click(cx.listener(|this, _, _, cx| this.reveal(cx)))
                    .render(),
                );
        } else if d.outcome == Outcome::NoFolder
            && let Some((_, file)) = &d.saved
        {
            let path = portable_path(file, std::env::home_dir().as_deref(), self.platform);
            let copied = self.copied_path.as_ref() == Some(&path);
            status = status.child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().truncate().child(text))
                    .child(
                        row()
                            .id("report-copy-location")
                            .tab_index(0)
                            .cursor_pointer()
                            .gap(px(4.))
                            .text_color(moon(readable(p.accent, p.panel_head)))
                            .hover(|s| s.underline())
                            .focus_visible(|s| s.underline())
                            .debug_selector(|| "report-location".into())
                            .tooltip(crate::panels::common::tooltip_face(
                                path.clone(),
                                false,
                                Some(420.),
                            ))
                            .when(copied, |r| r.child(icon("icons/check.svg", p.green_text)))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(design::mono())
                                    .text_size(design::t_body_step_px(cx, -2.))
                                    .child(path.clone()),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                                this.copied_path = Some(path.clone());
                                this.changed_clipboard(cx);
                                cx.notify();
                            })),
                    ),
            );
        } else {
            status =
                status
                    .when(
                        matches!(
                            d.outcome,
                            Outcome::Busy | Outcome::Full | Outcome::Failed | Outcome::Incomplete
                        ),
                        |s| {
                            s.child(icon("icons/triangle-alert.svg", p.amber))
                                .text_color(moon(p.text))
                        },
                    )
                    .when(d.outcome == Outcome::Shown, |s| {
                        s.child(icon("icons/circle-check.svg", p.green))
                    })
                    .child(div().min_w_0().child(text).when(
                        d.outcome == Outcome::Shown,
                        |message| {
                            message.flex().flex_col().items_start().child(
                                link("report-new", t!("problem_report.new").to_string(), cx)
                                    .padding_x(0.)
                                    .on_click(
                                        cx.listener(|this, _, w, cx| this.restart(w, cx, false)),
                                    )
                                    .render(),
                            )
                        },
                    ));
        }
        let action = match (linux, waiting) {
            (true, true) => t!("problem_report.wait_show"),
            (true, false) => t!("problem_report.show_file"),
            (false, true) => t!("problem_report.wait"),
            (false, false) => t!("problem_report.copy"),
        };
        let ink = p.ink_on(p.accent);
        let label = moon_ui::MoonButtonSegment::new(action.to_string()).weight(600.);
        let mut button = MoonButton::new("report-send")
            .variant(MoonButtonVariant::Solid)
            .tab_stop(true)
            .mono(false)
            .size(MoonButtonSize::Custom {
                height: button_height(cx, 36., 17.),
                radius: 7.,
                font_size: design::body_font_base(cx, -0.5),
                line_height: 17.,
                gap: 7.,
            })
            .padding_x(if width < 580. { 12. } else { 18. })
            .segment(if waiting { label.color(ink) } else { label })
            .loading(waiting);
        if !linux {
            button = button
                .leading_icon(MoonButtonIconSlot::new("icons/copy.svg").size(15.))
                .loading_icon_slot(MoonButtonIconSlot::new("icons/loader.svg").color(ink));
            if waiting && let Some(count) = copy_count(d) {
                button = button.segment(
                    moon_ui::MoonButtonSegment::new(count)
                        .color(ink)
                        .mono(true)
                        .weight(600.),
                );
            }
        }
        bar = bar.child(status).child(
            div()
                .flex_none()
                .debug_selector(|| "report-action".into())
                .child(
                    button
                        .on_click(cx.listener(|this, _, w, cx| {
                            if this.session.borrow().draft.failed {
                                this.restart(w, cx, true);
                            } else if matches!(
                                this.session.borrow().draft.outcome,
                                Outcome::Shown | Outcome::NoFolder
                            ) {
                                this.reveal(cx);
                            } else {
                                this.request_copy(cx);
                            }
                            cx.notify();
                        }))
                        .render(),
                ),
        );
        bar
    }
}
