//! Exact rendered pictures, their inclusion order and recoverable omissions.
use super::*;

/// Translate only typed capture outcomes. A private implementation name must never be shown.
fn reason(reason: &NoPicture) -> String {
    match reason {
        NoPicture::Unsupported => t!("problem_report.linux"),
        NoPicture::OldSystem => t!("problem_report.old"),
        NoPicture::SmallScale => t!("problem_report.small_scale"),
        #[cfg(any(windows, target_os = "macos", test))]
        NoPicture::OutOfTime => t!("problem_report.out_of_time"),
        #[cfg(any(windows, target_os = "macos", test))]
        NoPicture::Stale => t!("problem_report.stale"),
        NoPicture::NotReadable => t!("problem_report.covered"),
        NoPicture::OpenLayer => t!("problem_report.layer"),
        NoPicture::Unproven => t!("problem_report.unproven"),
    }
    .to_string()
}

/// Preserve the caption and all four edges of the image at every size.
pub(super) fn picture(d: &Draft, shot: Shot) -> Option<impl IntoElement> {
    let image = selected(d, shot)?;
    Some(img(image).object_fit(ObjectFit::Contain).size_full())
}

/// A platform refusal can follow a minimized or unproven first candidate.
fn unsupported(d: &Draft) -> Option<&NoPicture> {
    if d.offers.iter().any(|o| o.picture.is_ok()) {
        return None;
    }
    d.offers
        .iter()
        .filter_map(|o| o.picture.as_ref().err())
        .find(|e| matches!(e, NoPicture::OldSystem | NoPicture::Unsupported))
}

/// The native deal title is formatted by trade_window::window::native_title.
fn trade_title(name: &str) -> Option<(&str, &str)> {
    let (coin, stamp) = name.strip_prefix("MoonTerminal - ")?.rsplit_once(" - ")?;
    let (_, time) = stamp.rsplit_once(' ')?;
    time.contains(':').then_some((coin, stamp))
}

/// Only multiple deals for the same coin need a closing timestamp.
pub(super) fn chip_label(name: &str, offers: &[super::super::model::Offer], cx: &App) -> String {
    let measure = |s: &str| design::ui_text_width_zoomed(cx, s, 13., 500., false);
    if let Some((coin, stamp)) = trade_title(name) {
        if offers
            .iter()
            .filter(|o| trade_title(&o.title).is_some_and(|(other, _)| other == coin))
            .nth(1)
            .is_none()
        {
            return design::fit_text(&t!("problem_report.deal", coin = coin), 116., measure).0;
        }
        let (date, time) = stamp.rsplit_once(' ').unwrap_or_default();
        let seconds = time.split('.').next().unwrap_or(time);
        // Reserve extra digits only for a collision in the offered list. A refreshed
        // title can already have milliseconds while the list still has whole seconds.
        let mut same_second = offers.iter().filter_map(|o| {
            let (other, stamp) = trade_title(&o.title)?;
            let (day, clock) = stamp.rsplit_once(' ')?;
            (other == coin && clock.split('.').next() == Some(seconds)).then_some((day, clock))
        });
        let mut precision = seconds;
        if let Some(first) = same_second.next() {
            for other in same_second {
                if first.0 != other.0 {
                    precision = date;
                    break;
                }
                if first.1 != other.1 {
                    precision = time;
                }
            }
        }
        let mut suffix = format!(" · {precision}");
        if measure(coin) + measure(&suffix) > 116. {
            suffix = format!(" {precision}");
        }
        if measure(&suffix) >= 116. {
            return precision.to_owned();
        }
        let (short, _) = design::fit_text(coin, (116. - measure(&suffix)).max(1.), measure);
        return format!("{short}{suffix}");
    }
    design::fit_text(name, 116., measure).0
}

/// Resolve collisions after shortening and after retakes have merged old and new offers.
pub(super) fn chip_names(offers: &[super::super::model::Offer], cx: &App) -> Vec<(String, String)> {
    let mut names: Vec<_> = offers
        .iter()
        .map(|offer| {
            let name = crate::display_text::flatten_lines(&offer.title);
            (chip_label(&name, offers, cx), name)
        })
        .collect();
    let mut counts = std::collections::HashMap::new();
    for (label, _) in &names {
        *counts.entry(label.clone()).or_insert(0) += 1;
    }
    for (i, (label, name)) in names.iter_mut().enumerate() {
        if counts[label.as_str()] > 1 {
            let prefix = format!("{} · ", i + 1);
            *name = format!("{prefix}{name}");
            *label = design::fit_text(&format!("{prefix}{label}"), 116., |s| {
                design::ui_text_width_zoomed(cx, s, 13., 500., false)
            })
            .0;
        }
    }
    names
}

/// The opening measurement and the rendered attachment must reserve the same space.
pub(super) fn has_frame(d: &Draft, platform: Platform) -> bool {
    let waiting = (!d.offered && !d.failed) || d.current.is_some_and(|s| picture(d, s).is_none());
    waiting
        || (platform != Platform::Linux
            && unsupported(d).is_none()
            && (d.current.is_some() || d.offers.len() > 1))
}

/// A previous-run incident cannot offer a screenshot of the current desktop by default.
pub(super) fn missing_text(d: &Draft, platform: Platform) -> String {
    if !d.offered && !d.failed || d.current.is_some() {
        t!("problem_report.preparing").to_string()
    } else if platform == Platform::Linux {
        t!("problem_report.linux").to_string()
    } else if let Some(error) = unsupported(d) {
        reason(error)
    } else if d.dropped.is_some() {
        t!("problem_report.none").to_string()
    } else if let Some(error) = d.offers.first().and_then(|o| o.picture.as_ref().err()) {
        reason(error)
    } else if d.frozen {
        t!("problem_report.no_freeze").to_string()
    } else if d.automatic {
        t!("problem_report.no_incident").to_string()
    } else {
        t!("problem_report.none").to_string()
    }
}

impl Report {
    /// Equal images are resent on every preview. Evict only ids that left this window.
    pub(super) fn sync_images(&mut self, d: &Draft, window: &mut Window) {
        let next: Vec<_> = d
            .offers
            .iter()
            .filter_map(|o| o.picture.as_ref().ok()?.as_ref().map(|p| p.shown.clone()))
            .collect();
        for prior in std::mem::replace(&mut self.images, next) {
            if !self.images.iter().any(|image| image.id == prior.id) {
                let _ = window.drop_image(prior);
            }
        }
    }

    /// Closing a draft retains CPU bytes but must not keep its GPU atlas entries.
    pub(in crate::problem_report) fn release_images(&mut self, cx: &mut App) {
        for image in self.images.drain(..) {
            cx.drop_image(image, None);
        }
    }

    /// Keep unavailable windows in place with their own reason.
    fn chips(&self, d: &Draft, cx: &Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        div()
            .id("report-chips")
            .w(px(158.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .overflow_y_scroll()
            .children(
                d.offers
                    .iter()
                    .zip(chip_names(&d.offers, cx))
                    .enumerate()
                    .map(|(i, (o, (label, name)))| {
                        let shot = o.shot;
                        let included = d.included.contains(&shot);
                        let tip = match &o.picture {
                            Ok(_) => name,
                            Err(error) => format!("{name} · {}", reason(error)),
                        };
                        let glyph = if o.picture.is_err() {
                            "icons/minus.svg"
                        } else if included {
                            "icons/check.svg"
                        } else {
                            "icons/plus.svg"
                        };
                        let available = o.picture.is_ok();
                        let active = d.included.len() > 1 && d.current == Some(shot);
                        div()
                            .id(("report-chip-host", i))
                            .when(!available, |chip| chip.opacity(0.55))
                            .flex_none()
                            .h(px(28.))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .rounded(px(6.))
                            .when(i == 0, |r| r.debug_selector(|| "report-chip".into()))
                            .tooltip(crate::panels::common::tooltip_face(tip, false, Some(420.)))
                            .when(available, |r| {
                                r.tab_index(0)
                                    .cursor_pointer()
                                    .focus_visible(|r| r.border_1().border_color(moon(p.accent)))
                                    .on_key_down(cx.listener(
                                        move |this, event: &KeyDownEvent, _, cx| {
                                            if matches!(
                                                event.keystroke.key.as_str(),
                                                "enter" | "space"
                                            ) && !event.is_held
                                            {
                                                this.session.borrow_mut().draft.select(shot);
                                                cx.notify();
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                            })
                            .child(
                                moon_ui::MoonListItem::new(("report-shot", i))
                                    .w_full()
                                    .h_full()
                                    .py_0()
                                    .px(px(9.))
                                    .rounded(px(6.))
                                    .disabled(!available)
                                    .bg(moon(p.card))
                                    .border_1()
                                    .border_color(moon(if active { p.accent } else { p.border }))
                                    .child(
                                        row()
                                            .w_full()
                                            .gap(px(6.))
                                            .text_size(design::t_body_step_px(cx, -1.))
                                            .text_color(moon(if included {
                                                p.text
                                            } else {
                                                readable(p.text_muted, p.card)
                                            }))
                                            .when(included, |r| r.font_weight(FontWeight::MEDIUM))
                                            .child(icon(
                                                glyph,
                                                if included { p.green_text } else { p.text_muted },
                                            ))
                                            .child(div().min_w_0().truncate().child(label)),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.session.borrow_mut().draft.select(shot);
                                        cx.notify();
                                    })),
                            )
                    }),
            )
    }

    /// Keep the frame while another window is available, even after removing the last shot.
    pub(super) fn attachments(
        &self,
        d: &Draft,
        width: f32,
        focused: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let unavailable = self.platform == Platform::Linux || unsupported(d).is_some();
        let waiting =
            (!d.offered && !d.failed) || d.current.is_some_and(|s| picture(d, s).is_none());
        let frame = has_frame(d, self.platform);
        let heading = caption(t!("problem_report.picture").to_string())
            .when(width < 420. && d.current.is_some(), |r| {
                r.h(px(44.)).flex_wrap()
            })
            .child(
                div()
                    .when(width < 420., |s| s.w_full().h(px(0.)))
                    .when(width >= 420., |s| s.flex_1()),
            )
            .when(d.current.is_some(), |r| {
                r.child(
                    link("report-retake", t!("problem_report.retake").to_string(), cx)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.borrow_mut().draft.retake();
                            cx.notify();
                        }))
                        .render(),
                )
                .child(
                    link("report-remove", t!("problem_report.remove").to_string(), cx)
                        .padding_x(0.)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.borrow_mut().draft.remove();
                            cx.notify();
                        }))
                        .render(),
                )
            });
        let stack = width < 40. + 410. + 12. + 158.;
        let hero_width = (width - 40.).clamp(1., 410.);
        let refusal = d
            .current
            .and_then(|id| d.offers.iter().find(|o| o.shot == id))
            .and_then(|o| o.retake.as_ref());
        // A retake happens after the window is sized. Keep the notice within
        // the attachment's height so the last disclosure stays above the footer.
        let notice_height = 19.;
        let notice_gap = 6.;
        let hero_height = if frame {
            240. * hero_width / 410.
        } else if width < 420. {
            78.
        } else {
            40.
        };
        let available = if refusal.is_some() {
            (hero_height - notice_height - notice_gap).max(1.)
        } else {
            hero_height
        };
        let mut area = row().h(px(available)).gap(px(12.));
        let mut hero = div()
            .id("report-frame")
            .h_full()
            .when(frame, |hero| hero.w(px(hero_width)).flex_none())
            .when(!frame, |hero| hero.flex_1())
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .when(frame, |r| r.border_1().border_color(moon(p.border)))
            .bg(moon(p.gutter))
            .overflow_hidden()
            .debug_selector(|| "report-frame".into());
        if waiting {
            hero = hero
                .gap(px(8.))
                .child(moon_ui::MoonSpinner::new())
                .child(missing_text(d, self.platform));
        } else if let Some(shot) = d.current
            && let Some(image) = picture(d, shot)
        {
            hero = hero
                .relative()
                .group("report-hero")
                .track_focus(&self.picture_focus)
                .child(image)
                .child(
                    div()
                        .absolute()
                        .top(px(8.))
                        .right(px(8.))
                        .opacity(if focused { 1. } else { 0. })
                        .group_hover("report-hero", |s| s.opacity(1.))
                        .p(px(6.))
                        .rounded(px(4.))
                        .bg(moon(p.shell_high))
                        .child(icon("icons/maximize.svg", p.text)),
                )
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| s.border_1().border_color(moon(p.accent)))
                .on_click(
                    cx.listener(move |this, _, w, cx| this.layer(Layer::Picture(shot), w, cx)),
                )
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                    if event.keystroke.key == "enter" {
                        this.layer(Layer::Picture(shot), w, cx);
                    }
                }));
        } else {
            let message = missing_text(d, self.platform);
            hero = hero
                .px(px(10.))
                .gap(px(10.))
                .text_color(moon(readable(p.text_muted, p.gutter)))
                .when(frame || width < 420., |r| r.flex_col())
                .when(!frame, |r| r.justify_start())
                .child(div().min_w_0().child(message))
                .when(!unavailable && d.offered, |r| {
                    r.when(!frame && width >= 420., |r| r.child(div().flex_1()))
                        .child(
                            MoonButton::new("report-restore")
                                .padding_x(10.)
                                .size(MoonButtonSize::Custom {
                                    height: button_height(cx, 26., 16.),
                                    radius: 5.,
                                    font_size: design::body_font_base(cx, -1.),
                                    line_height: 16.,
                                    gap: 6.,
                                })
                                .mono(false)
                                .tab_stop(true)
                                .label(
                                    if d.dropped.is_some() {
                                        t!("problem_report.restore")
                                    } else {
                                        t!("problem_report.take")
                                    }
                                    .to_string(),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let mut state = this.session.borrow_mut();
                                    let draft = &mut state.draft;
                                    if let Some(shot) = draft.dropped {
                                        draft.select(shot);
                                    } else {
                                        draft.retake();
                                    }
                                    cx.notify();
                                }))
                                .render(),
                        )
                });
        }
        area = area.child(hero);
        if frame && !stack && !d.offers.is_empty() {
            area = area.child(self.chips(d, cx));
        }
        div()
            .flex_none()
            .child(heading)
            .child(area)
            .when_some(refusal, |r, error| {
                r.child(
                    row()
                        .gap(px(6.))
                        .h(px(notice_height))
                        .mt(px(notice_gap))
                        .text_color(moon(p.text))
                        .debug_selector(|| "report-retake-refusal".into())
                        .child(icon("icons/triangle-alert.svg", p.amber))
                        .child(div().min_w_0().truncate().child(reason(error))),
                )
            })
            .when(stack && frame && !d.offers.is_empty(), |r| {
                r.child(
                    div()
                        .mt(px(6.))
                        .h(px((d.offers.len().min(7) * 34 - 6) as f32))
                        .child(self.chips(d, cx)),
                )
            })
    }

    /// An auxiliary image has no lifetime beyond the report that owns it.
    pub(in crate::problem_report) fn close_enlargement(&mut self, cx: &mut App) {
        if let Some(handle) = self.enlargement.take() {
            let _ = handle.update(cx, |_, w, _| w.remove_window());
        }
    }

    /// An owned, unregistered window can never appear in the report's capture inventory.
    pub(super) fn enlarge(&mut self, shot: Shot, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.enlargement.is_some() {
            return false;
        }
        let Some(display) = window.display(cx) else {
            return false;
        };
        let session = self.session.clone();
        let Some(image) = selected(&session.borrow().draft, shot) else {
            return false;
        };
        let owner = window.window_handle();
        let mut options = crate::window::windowing::tool_window_options(
            t!("problem_report.picture").to_string(),
            WindowBounds::Windowed(display.visible_bounds()),
            None,
            Some(owner),
        );
        options.titlebar = None;
        options.display_id = Some(display.id());
        options.is_resizable = false;
        options.is_movable = false;
        let editor = cx.weak_entity();
        let opened = cx.open_window(options, move |w, app| {
            app.new(|app| {
                let focus = app.focus_handle();
                w.focus(&focus, app);
                let handle = w.window_handle();
                app.on_release(move |_: &mut Enlargement, app| {
                    app.defer(move |app| {
                        let _ = owner.update(app, |_, w, app| {
                            let _ = editor.update(app, |this, cx| {
                                if this.enlargement != Some(handle) {
                                    return;
                                }
                                this.enlargement = None;
                                if matches!(
                                    this.session.borrow().layer,
                                    Layer::Picture(_) | Layer::PreviewPicture(_)
                                ) {
                                    this.dismiss(w, cx);
                                }
                            });
                        });
                    });
                })
                .detach();
                Enlargement {
                    focus,
                    image,
                    session,
                    shot,
                }
            })
        });
        self.enlargement = opened.ok().map(Into::into);
        self.enlargement.is_some()
    }
}

/// Consult the authoritative inclusion list again on click, after the last painted frame.
fn selected(d: &Draft, shot: Shot) -> Option<std::sync::Arc<RenderImage>> {
    if !d.included.contains(&shot) {
        return None;
    }
    d.offers
        .iter()
        .find(|o| o.shot == shot)?
        .picture
        .as_ref()
        .ok()?
        .as_ref()
        .map(|p| p.shown.clone())
}

#[cfg(all(test, windows))]
pub(super) mod tests;

/// The image stays in the editor's atlas lease for as long as it remains current.
struct Enlargement {
    focus: FocusHandle,
    image: std::sync::Arc<RenderImage>,
    session: Session,
    shot: Shot,
}

impl Render for Enlargement {
    /// A click anywhere or Escape returns to the surface underneath.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let current = selected(&self.session.borrow().draft, self.shot)
            .is_some_and(|im| im.id == self.image.id);
        if !current {
            window.defer(cx, |w, _| w.remove_window());
        }
        let view = window.viewport_size();
        let pixels = self.image.size(0);
        let width = pixels.width.0.max(1) as f32;
        let height = pixels.height.0.max(1) as f32;
        let pad = 16.;
        let hint = 20.;
        let gap = 12.;
        let margin = 2. * pad + 2.;
        let scale = ((f32::from(view.width) - margin) / width)
            .min((f32::from(view.height) - margin - gap - hint) / height)
            .max(0.);
        div()
            .id("report-zoom")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(moon(p.gutter))
            .text_color(moon(p.text))
            .cursor_pointer()
            .p(px(pad))
            .gap(px(gap))
            .when(current, |r| {
                r.child(
                    div()
                        .flex_none()
                        .w(px((width * scale).floor() + 2.))
                        .h(px((height * scale).floor() + 2.))
                        .border_1()
                        .border_color(moon(p.border))
                        .overflow_hidden()
                        .debug_selector(|| "report-zoom-picture".into())
                        .child(
                            img(self.image.clone())
                                .object_fit(ObjectFit::Contain)
                                .size_full(),
                        ),
                )
            })
            .child(
                div()
                    .flex_none()
                    .h(px(hint))
                    .line_height(px(hint))
                    .debug_selector(|| "report-zoom-hint".into())
                    .child(t!("problem_report.close_hint").to_string()),
            )
            .on_click(|_, w, _| w.remove_window())
            .on_key_down(|e, w, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    w.remove_window();
                }
            })
    }
}
