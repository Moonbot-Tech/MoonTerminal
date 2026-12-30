//! Report editor and its keyboard-accessible secondary surfaces.
use super::{
    model::{LogIssue, NoPicture, Shot},
    state::{Draft, Layer, MAX_WORDS, Outcome, Stage},
    window::{self, Session},
};
use crate::design::{self, moon};
use gpui::{prelude::FluentBuilder as _, *};
use moon_core::problem_report::{
    input::{OrderState, Origin, Side},
    logs::{CoverageState, Source},
};
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonButtonSize, MoonButtonVariant, MoonPalette, MoonTextArea,
    MoonTextAreaEvent, MoonTextAreaSize, MoonTextAreaState, MoonTone,
};
use rust_i18n::t;

mod attachments;
mod footer;
mod preview;
#[cfg(test)]
mod tests;

const DISCLOSURE_LINE: f32 = 18.;
const DISCLOSURE_STEP: f32 = -1.5;

/// The title and incident cards follow the header's selected city at the event instant.
fn clock(at: i64) -> String {
    clock_in(at, &crate::chartdx::axes::display_zone())
}

/// Keep a fixed-width clock even when an incident has an out-of-range timestamp.
fn clock_in(at: i64, zone: &jiff::tz::TimeZone) -> String {
    let time = moon_core::util::display_time::format_chart_clock(at, zone, true, at);
    if time.is_empty() {
        "--:--:--".into()
    } else {
        time
    }
}

/// Only public diagnosis labels may enter the card. Never echo a transport error.
fn fault(reason: Option<&str>) -> String {
    if let Some(reason) = reason {
        if matches!(
            reason,
            "core_status.restart.status" | "core_run.status_offline" | "status.connecting"
        ) {
            return t!(reason).to_string();
        }
        for suffix in [
            "no_response",
            "unparsed",
            "access",
            "unidentified",
            "syncing",
            "stalled",
            "aborted",
            "key_empty",
            "key_unparsable",
            "endpoint_invalid",
            "endpoint_unresolved",
            "local_port",
        ] {
            let key = format!("core_status.fault.short.{suffix}");
            let label = t!(key.as_str()).to_string();
            if reason == key || reason == label {
                return label;
            }
        }
    }
    t!("core_status.fault.short.unknown").to_string()
}

/// Only sections actually appended to the file count as log coverage.
fn has_log(preview: &super::model::Preview, source: Source) -> bool {
    match source {
        Source::Terminal => preview.sections.iter().any(|s| s.title == "Лог терминала"),
        Source::Core(uid) => {
            let title = format!("Лог ядра {uid}");
            preview.sections.iter().any(|s| s.title == title)
        }
    }
}

/// Disk policy is global. Core sources share a line only when severity and retained tail agree.
fn log_notices(preview: &super::model::Preview) -> impl Iterator<Item = (bool, String)> {
    use CoverageState::*;
    use LogIssue::*;
    let mut groups: Vec<(_, Vec<Source>)> = Vec::new();
    for &(source, issue) in &preview.incomplete {
        let issue = match issue {
            Warning(Whole) => continue,
            Warning(NotTaken(_)) => Warning(NoLines),
            other => other,
        };
        let disk = issue == Warning(DiskOff);
        let tail = if disk {
            preview
                .sections
                .iter()
                .any(|s| s.title == "Лог терминала" || s.title.starts_with("Лог ядра "))
        } else {
            issue == Warning(Busy) && has_log(preview, source)
        };
        let key = (issue, !disk && source == Source::Terminal, tail);
        if let Some((_, sources)) = groups.iter_mut().find(|(k, _)| *k == key) {
            sources.push(source);
        } else {
            groups.push((key, vec![source]));
        }
    }
    groups.into_iter().map(|((issue, _, tail), sources)| {
        let log = match sources.as_slice() {
            [Source::Terminal] => t!("problem_report.terminal").to_string(),
            [Source::Core(uid)] => t!("problem_report.core_log", uid = uid).to_string(),
            _ => {
                let n = sources.len() as u64;
                let key = crate::display_text::plural_key("problem_report.core_logs", n);
                t!(key.as_str(), n = n).to_string()
            }
        };
        let plural = sources.len() > 1;
        let mut label = match issue {
            Warning(DiskOff) => t!("problem_report.disk_off").to_string(),
            Warning(Busy) if plural => t!("problem_report.logs_busy", source = log).to_string(),
            Warning(Busy) => t!("problem_report.log_busy", source = log).to_string(),
            Warning(StreamOff) if plural => {
                t!("problem_report.streams_off", source = log).to_string()
            }
            Warning(StreamOff) => t!("problem_report.stream_off", source = log).to_string(),
            Limited | Warning(Cut) if plural => {
                t!("problem_report.logs_cut", source = log).to_string()
            }
            Limited | Warning(Cut) => t!("problem_report.cut", source = log).to_string(),
            _ if plural => t!("problem_report.logs_missing", source = log).to_string(),
            _ => t!("problem_report.missing", source = log).to_string(),
        };
        if tail {
            label.push_str(&format!(", {}", t!("problem_report.tail")));
        }
        (issue != Limited, label)
    })
}

/// A missing or partial source must not promise a full log.
fn inside(d: &Draft) -> String {
    let Some(preview) = &d.preview else {
        return t!("problem_report.preparing").to_string();
    };
    if !preview.pending.is_empty() {
        return t!("problem_report.preparing").to_string();
    }
    let terminal = has_log(preview, Source::Terminal);
    let cores = preview
        .sections
        .iter()
        .any(|s| s.title.starts_with("Лог ядра "));
    let any = terminal || cores;
    match (d.automatic, d.frozen, any) {
        (true, true, false) => t!("problem_report.freeze_no_log"),
        (true, true, true) => t!("problem_report.freeze"),
        (true, false, false) => t!("problem_report.incident_no_log"),
        (true, false, true) => t!("problem_report.incident"),
        _ if !any && d.cores.is_empty() => t!("problem_report.version_only"),
        _ if !any => t!("problem_report.without_logs"),
        _ if d.cores.is_empty() => t!("problem_report.terminal_only"),
        _ if !cores => t!("problem_report.no_log"),
        _ if !terminal || !preview.incomplete.is_empty() => {
            t!("problem_report.partial")
        }
        _ => t!("problem_report.inside"),
    }
    .to_string()
}

/// Use the trading vocabulary common to all interface languages.
fn side_name(side: Option<Side>) -> &'static str {
    match side {
        Some(Side::Buy) => "BUY",
        Some(Side::Sell) => "SELL",
        Some(Side::Long) => "LONG",
        Some(Side::Short) => "SHORT",
        None => "",
    }
}

/// Translate frozen facts at render time so a retained draft follows the interface language.
fn object(d: &Draft) -> Option<(String, String)> {
    let press = d.source.as_ref()?;
    let coin = press.coin.as_deref().unwrap_or_default();
    let core = |uid| {
        d.cores
            .iter()
            .find(|c| c.uid == uid)
            .map(|c| crate::display_text::flatten_lines(&c.name))
            .unwrap_or_else(|| t!("problem_report.core", uid = uid).to_string())
    };
    Some(match &press.origin {
        Origin::Ticker | Origin::StatusBar | Origin::Hotkey { .. } => return None,
        Origin::Crash { at } | Origin::AttachedCrash { at, .. } => (
            t!("problem_report.crash", time = &clock(*at)[..5]).to_string(),
            String::new(),
        ),
        Origin::Frozen { since, .. } => (
            t!("problem_report.frozen", time = &clock(*since)[..5]).to_string(),
            String::new(),
        ),
        Origin::CoreFault { uid, reason, .. } => {
            let detail = d.local_fault.as_ref();
            let name = detail.map_or_else(
                || core(*uid),
                |f| crate::display_text::flatten_lines(&f.name),
            );
            let mut line = Vec::new();
            if let Some(ms) = detail.and_then(|f| f.elapsed_ms) {
                let seconds = ms / 1_000;
                line.push(
                    t!(
                        &crate::display_text::plural_key("problem_report.silence", seconds),
                        n = seconds
                    )
                    .to_string(),
                );
            }
            if detail.is_some_and(|f| f.retrying) {
                line.push(t!("problem_report.reconnecting").to_string());
            }
            (
                format!("{name} · {}", fault(reason.as_deref())),
                line.join(", "),
            )
        }
        Origin::OrderRow {
            order,
            price,
            state,
        } => {
            let side = side_name(order.side);
            let mut details = vec![match price {
                Some(v) if !side.is_empty() => {
                    t!("problem_report.order_price", side = side, price = v).to_string()
                }
                Some(v) => v.to_string(),
                None => side.to_owned(),
            }];
            if let Some(state) = state {
                details.push(
                    match state {
                        OrderState::Entry {
                            phase: "BuySet",
                            percent: 0.,
                        } => t!("problem_report.unfilled"),
                        OrderState::PositionOpen => t!("problem_report.position"),
                        OrderState::Entry { percent, .. } => t!(
                            "problem_report.entry_fill",
                            pct = moon_core::util::fmt::fixed_trimmed(f64::from(*percent), 1)
                        ),
                    }
                    .to_string(),
                );
            }
            details.retain(|v| !v.is_empty());
            (
                format!(
                    "{} · {}",
                    t!("problem_report.order", coin = coin),
                    core(order.uid)
                ),
                details.join(", "),
            )
        }
        Origin::Deal { trade, .. } | Origin::TradeRow(trade) => {
            let mut details = vec![side_name(trade.order.side).to_owned()];
            if let Some(time) = trade
                .closed
                .and_then(moon_core::util::display_time::wall_from_millis)
            {
                let stamp = time.strftime("%d.%m %H:%M:%S").to_string();
                details.push(if trade.offset_secs.is_some() {
                    format!("{stamp} UTC")
                } else {
                    stamp
                });
            }
            if let Origin::Deal { display, .. } = &press.origin
                && let Some(message) = &display.local_screen
            {
                if display.failure.is_some() {
                    details.clear();
                }
                details.push(format!("«{message}»"));
            }
            details.retain(|v| !v.is_empty());
            (
                format!(
                    "{} · {}",
                    t!("problem_report.deal", coin = coin),
                    core(trade.order.uid)
                ),
                details.join(", "),
            )
        }
    })
}

/// Ordinary trades and orders use a chart glyph. Incidents and failed replays use a warning.
fn warning(d: &Draft) -> bool {
    d.automatic
        || d.source.as_ref().is_some_and(|press| match &press.origin {
            Origin::CoreFault { .. } => true,
            Origin::Deal { display, .. } => display.failure.is_some(),
            _ => false,
        })
}

/// Do not re-enter fullscreen after the user already left it via native controls.
fn restore_fullscreen(expanded: bool, fullscreen: bool) -> bool {
    expanded && fullscreen
}

/// The platform editor owns selection, composition and native copy/cut bindings.
pub(super) struct Report {
    pub session: Session,
    input: Entity<MoonTextAreaState>,
    focus: FocusHandle,
    picture_focus: FocusHandle,
    lines: Option<preview::Lines>,
    indexing: Option<(std::sync::Arc<str>, preview::Layout, Task<()>)>,
    images: Vec<std::sync::Arc<RenderImage>>,
    scroll: UniformListScrollHandle,
    position: std::rc::Rc<preview::Position>,
    platform: Platform,
    title: String,
    copied_path: Option<String>,
    expanded: bool,
    editor_scroll: ScrollHandle,
    names_scroll: ScrollHandle,
    enlargement: Option<AnyWindowHandle>,
}

/// The footer depends on the platform's file transfer mechanism.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Platform {
    Windows,
    Mac,
    Linux,
}

impl Platform {
    /// The native editor and its initial height use the same attachment policy.
    pub(super) fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Linux
        }
    }
}

/// Fit the known rows once. Updates after opening only change the scrollable middle.
pub(super) fn opening_height(
    state: &super::state::State,
    width: f32,
    platform: Platform,
    cx: &App,
) -> f32 {
    let d = &state.draft;
    let subject = match object(d) {
        Some((_, details)) if details.is_empty() => 40.,
        Some(_)
            if matches!(
                d.source.as_ref().map(|s| &s.origin),
                Some(Origin::Deal { .. })
            ) =>
        {
            78.
        }
        Some(_) => 59.,
        None if state.previous.is_some() => 59.,
        None => 0.,
    };
    let frame = attachments::has_frame(d, platform);
    let chips = if frame && width < 620. && !d.offers.is_empty() {
        6. + (d.offers.len().min(7) * 34 - 6) as f32
    } else {
        0.
    };
    let notices = d.preview.as_ref().map_or(0, |p| log_notices(p).count());
    // Header, footer, body insets and gaps, two labels, input, picture, and disclosure lines.
    let chrome = 38. + 62. + 32. + 2. * 16. + 2. * 26.;
    let facts = 44.
        + privacy_wrap_height(width, cx)
        + if !d.cores.is_empty() || d.preview.is_none() {
            24.
        } else {
            0.
        };
    let total = chrome
        + message_height(&state.words, width, cx)
        + facts
        + chips
        + if frame { 240. } else { 40. }
        + if subject > 0. { subject + 16. } else { 0. }
        + 24. * notices as f32
        + if d.folder_failed { 34. } else { 0. };
    total.min(700.)
}

impl Report {
    /// Clear the input only when the trader explicitly starts a new report.
    pub(super) fn clear_words(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |field, cx| field.set_value("", window, cx));
        self.lines = None;
        self.layer(Layer::Editor, window, cx);
    }

    /// Start observing a new native window without restarting the retained collection.
    pub fn new(session: Session, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = Self::editor(session, window, cx);
        this.watch(window, cx);
        this
    }

    /// Build the same editor for a native host or an isolated fixture.
    fn editor(session: Session, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            MoonTextAreaState::new(window, cx)
                .auto_grow(2, 5)
                .submit_on_enter(false)
                .placeholder(t!("problem_report.placeholder").to_string())
                .default_value(session.borrow().words.clone())
                .validate(|v, _| v.chars().count() <= MAX_WORDS)
        });
        cx.subscribe(&input, |this, field, event, cx| {
            if matches!(event, MoonTextAreaEvent::Change) {
                this.session.borrow_mut().edit(&field.read(cx).value());
                cx.notify();
            }
        })
        .detach();
        input.update(cx, |field, cx| field.focus(window, cx));
        Self {
            session,
            input,
            focus: cx.focus_handle(),
            picture_focus: cx.focus_handle(),
            lines: None,
            indexing: None,
            images: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            position: Default::default(),
            title: String::new(),
            copied_path: None,
            expanded: false,
            editor_scroll: ScrollHandle::new(),
            names_scroll: ScrollHandle::new(),
            enlargement: None,
            platform: Platform::current(),
        }
    }

    /// Focus the mounted surface so typing cannot change a hidden draft.
    fn layer(&mut self, layer: Layer, window: &mut Window, cx: &mut Context<Self>) {
        if let Layer::Picture(shot) | Layer::PreviewPicture(shot) = layer
            && !self.enlarge(shot, window, cx)
        {
            return;
        }
        if layer == Layer::Preview && !window.is_fullscreen() && !self.expanded {
            self.expanded = true;
            window.toggle_fullscreen();
        }
        self.session.borrow_mut().layer = layer;
        if layer == Layer::Editor {
            self.input.update(cx, |field, cx| field.focus(window, cx));
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// Escape and the title-bar close button dismiss the same topmost surface.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.borrow_mut().escape() {
            window.remove_window();
            return;
        }
        let next = self.session.borrow().layer;
        self.layer(next, window, cx);
    }

    /// Observe the clipboard after MoonUI has processed keyboard or context-menu copy and cut.
    fn changed_clipboard(&self, cx: &mut Context<Self>) {
        cx.defer(window::check);
    }

    /// Keep close handling ahead of the editor's Escape binding.
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.key == "escape" {
            cx.stop_propagation();
            self.dismiss(window, cx);
        }
    }

    /// Keep a full number/name pair for every row in the two-column list.
    fn facts(&self, d: &Draft, width: f32, height: f32, cx: &Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let mut col = div()
            .debug_selector(|| "report-disclosure".into())
            .flex()
            .flex_col()
            .gap(px(6.))
            .text_size(design::t_body_step_px(cx, DISCLOSURE_STEP))
            .line_height(px(DISCLOSURE_LINE))
            .text_color(moon(readable(p.text_muted, p.window)));
        if let Some(preview) = &d.preview {
            for (warning, label) in log_notices(preview) {
                col = col.child(
                    row()
                        .gap(px(8.))
                        .when(warning, |row| {
                            row.text_color(moon(p.text))
                                .child(icon("icons/triangle-alert.svg", p.amber))
                        })
                        .child(div().min_w_0().child(label)),
                );
            }
        }
        let inside = inside(d);
        col = col.child(t!("problem_report.privacy").to_string()).child(
            row()
                .justify_between()
                .child(div().min_w_0().child(inside))
                .child(
                    link(
                        "report-preview",
                        t!("problem_report.preview").to_string(),
                        cx,
                    )
                    .padding_x(0.)
                    .on_click(cx.listener(|this, _, w, cx| this.layer(Layer::Preview, w, cx)))
                    .render(),
                ),
        );
        if !d.cores.is_empty() {
            let heading = format!("{}:", t!("problem_report.names"));
            let measure =
                |s: &str| design::ui_text_width_zoomed(cx, s, design::BODY_TEXT - 1.5, 500., false);
            let many = d.cores.len() > 4
                || (d.cores.len() > 1
                    && measure(&heading)
                        + d.cores
                            .iter()
                            .map(|core| {
                                12. + measure(&core.uid.to_string())
                                    + measure(&crate::display_text::flatten_lines(&core.name))
                            })
                            .sum::<f32>()
                        > width - 40.);
            let mut names = row()
                .min_w_0()
                .gap(px(4.))
                .child(div().flex_none().child(heading));
            for (index, core) in d.cores.iter().take(if many { 1 } else { 4 }).enumerate() {
                let name = crate::display_text::flatten_lines(&core.name);
                names = names
                    .child(
                        div()
                            .flex_none()
                            .when(index > 0, |r| r.ml(px(4.)))
                            .child(core.uid.to_string()),
                    )
                    .child(
                        div()
                            .id(("report-inline-name", index))
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(moon(readable(p.text, p.window)))
                            .child(name.clone())
                            .tooltip(crate::panels::common::tooltip_face(name, false, Some(420.))),
                    );
            }
            col = col.child(row().gap(px(8.)).child(names).when(many, |r| {
                let r = r
                    .child(
                        div().flex_none().child(
                            t!("problem_report.more", count = d.cores.len() - 1).to_string(),
                        ),
                    )
                    .child(div().flex_1());
                let view = cx.weak_entity();
                let trigger = div()
                    .id("report-names")
                    .debug_selector(|| "report-names-trigger".into())
                    .tab_index(0)
                    .cursor_pointer()
                    .text_color(moon(readable(p.accent, p.window)))
                    .hover(|s| s.underline())
                    .focus_visible(|s| s.underline())
                    .child(t!("problem_report.show").to_string())
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                        if matches!(event.keystroke.key.as_str(), "space" | "enter")
                            && !event.is_held
                        {
                            this.layer(Layer::Names, w, cx);
                            cx.stop_propagation();
                        }
                    }));
                let rows = ((height - 72.) / 26.).floor().clamp(1., 10.) as usize;
                r.child(
                    moon_ui::MoonPopover::new("report-names-popup")
                        .placement(moon_ui::MoonPopoverPlacement::TopEnd)
                        .content_width((width - 64.).max(1.))
                        .open(self.session.borrow().layer == Layer::Names)
                        .on_open_change(move |open, w, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.layer(if open { Layer::Names } else { Layer::Editor }, w, cx)
                            });
                        })
                        .trigger(trigger)
                        .content(self.names(d, rows, cx)),
                )
            }));
        }
        col
    }

    /// Only the middle column scrolls. A long message never displaces the primary action.
    fn body(
        &self,
        state: &super::state::State,
        focused: bool,
        width: f32,
        height: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let d = &state.draft;
        let p = MoonPalette::active(cx);
        // A short work area can cap the requested window height. Share the extra
        // line across the top inset and two gaps without shrinking the picture.
        let extra = privacy_wrap_height(width, cx);
        let spacing = if extra > 0. && height < opening_height(state, width, self.platform, cx) {
            (16. - extra / 3.).max(8.)
        } else {
            16.
        };
        let mut body = div()
            .id("report-body")
            .track_scroll(&self.editor_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(20.))
            .py(px(spacing))
            .flex()
            .flex_col()
            .gap(px(spacing));
        let card = object(d);
        if card.is_some() || state.previous.is_some() {
            let (title, details) = card.unwrap_or_else(|| {
                (
                    d.offers.first().map_or_else(
                        || t!("problem_report.title").to_string(),
                        |o| o.title.clone(),
                    ),
                    clock(d.at),
                )
            });
            body = body.child(
                row()
                    .flex_none()
                    .px(px(12.))
                    .py(px(9.))
                    .gap(px(10.))
                    .rounded(px(7.))
                    .bg(moon(p.card))
                    .border_1()
                    .border_color(moon(p.border))
                    .child(icon(
                        if warning(d) {
                            "icons/triangle-alert.svg"
                        } else {
                            "icons/chart-candlestick.svg"
                        },
                        if warning(d) { p.amber } else { p.text_muted },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .when(!details.is_empty(), |r| {
                                r.child(
                                    div()
                                        .text_color(moon(readable(p.text_soft, p.card)))
                                        .child(details),
                                )
                            }),
                    )
                    .when(state.previous.is_some(), |r| {
                        r.child(
                            link("report-swap", t!("problem_report.swap").to_string(), cx)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.session.borrow_mut().swap();
                                    this.lines = None;
                                    cx.notify();
                                }))
                                .render(),
                        )
                    }),
            );
        }
        let label = if d.automatic {
            t!("problem_report.before")
        } else {
            t!("problem_report.what")
        };
        body.child(
            div().flex_none().child(caption(label.to_string())).child(
                MoonTextArea::new("report-message")
                    .state(&self.input)
                    .auto_grow(2, 5)
                    .mono(false)
                    .tone(MoonTone::Accent)
                    .clean_on_escape_enabled(false)
                    .size(MoonTextAreaSize::Custom {
                        height: message_height(&state.words, width, cx),
                        font_size: design::body_font_base(cx, 0.),
                        line_height: 17.,
                        pad_x: 12.,
                        pad_y: 9.,
                        radius: 7.,
                    }),
            ),
        )
        .child(self.attachments(d, width, focused, cx))
        .child(div().flex_none().child(self.facts(d, width, height, cx)))
    }
}

impl Render for Report {
    /// Keep the editor mounted under the lookup and preserve its scroll across file navigation.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        let title = t!("problem_report.title").to_string();
        if self.title != title {
            window.set_window_title(&title);
            self.title = title;
            self.input.update(cx, |field, cx| {
                field.sync_placeholder(t!("problem_report.placeholder").to_string(), cx)
            });
        }
        let width = f32::from(window.viewport_size().width);
        let session = self.session.clone();
        let state = session.borrow();
        let d = &state.draft;
        let height = f32::from(window.viewport_size().height);
        let layer = match state.layer {
            Layer::Picture(_) => Layer::Editor,
            Layer::PreviewPicture(_) => Layer::Preview,
            other => other,
        };
        if self.expanded && layer != Layer::Preview {
            if restore_fullscreen(self.expanded, window.is_fullscreen()) {
                window.toggle_fullscreen();
            }
            self.expanded = false;
        }
        if let Some(handle) = self.enlargement {
            let visible = matches!(state.layer, Layer::Picture(_) | Layer::PreviewPicture(_));
            if !visible {
                self.enlargement = None;
            }
            cx.defer(move |app| {
                let _ = handle.update(app, |_, w, _| {
                    if visible {
                        w.refresh();
                    } else {
                        w.remove_window();
                    }
                });
            });
        }
        if d.outcome != Outcome::NoFolder {
            self.copied_path = None;
        }
        self.sync_images(d, window);
        let title = if layer == Layer::Preview {
            t!("problem_report.outgoing")
        } else {
            t!("problem_report.title")
        };
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key))
            .capture_action(cx.listener(|this, _: &gpui_component::input::Copy, _, cx| {
                this.changed_clipboard(cx)
            }))
            .capture_action(
                cx.listener(|this, _: &gpui_component::input::Cut, _, cx| {
                    this.changed_clipboard(cx)
                }),
            )
            .bg(moon(p.window))
            .text_color(moon(p.text))
            .font_family(design::ui_font())
            .text_size(design::t_body_step_px(cx, -1.))
            .line_height(px(19.))
            .child(
                row()
                    .flex_none()
                    .h(px(38.))
                    .pl(px(20.))
                    .pr(px(12.))
                    .gap(px(8.))
                    .bg(moon(p.shell_high))
                    .border_b_1()
                    .border_color(moon(p.border_soft))
                    .debug_selector(|| "report-header".into())
                    .child(
                        moon_ui::MoonWindowFrame::tool("problem-report-title", 0.)
                            .drag_handle()
                            .flex()
                            .flex_1()
                            .h_full()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(design::t_body_step_px(cx, -0.5))
                                    .min_w_0()
                                    .truncate()
                                    .debug_selector(|| "report-heading".into())
                                    .child(title.to_string()),
                            )
                            .when(
                                width >= 420.
                                    && matches!(layer, Layer::Editor | Layer::Names)
                                    && !d.automatic,
                                |r| {
                                    r.child(
                                        div()
                                            .font_family(design::mono())
                                            .ml(px(4.))
                                            .text_size(design::t_body_step_px(cx, -2.))
                                            .debug_selector(|| "report-clock".into())
                                            .text_color(moon(readable(p.text_muted, p.shell_high)))
                                            .child(clock(d.at)),
                                    )
                                },
                            ),
                    )
                    .when(layer == Layer::Preview, |r| {
                        r.child(
                            div().debug_selector(|| "report-back".into()).child(
                                link("report-back", t!("problem_report.back").to_string(), cx)
                                    .on_click(cx.listener(|this, _, w, cx| this.dismiss(w, cx)))
                                    .render(),
                            ),
                        )
                    })
                    .child(
                        MoonButton::new("report-close")
                            .ghost()
                            .small()
                            .tab_stop(true)
                            .icon("icons/close.svg")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.dismiss(window, cx);
                            }))
                            .render(),
                    ),
            );
        match layer {
            Layer::Editor | Layer::Names | Layer::Picture(_) => {
                root = root
                    .child(self.body(
                        &state,
                        self.picture_focus.is_focused(window),
                        width,
                        height,
                        cx,
                    ))
                    .when(d.folder_failed && d.outcome != Outcome::NoFolder, |root| {
                        root.child(
                            row()
                                .flex_none()
                                .px(px(20.))
                                .py(px(8.))
                                .gap(px(8.))
                                .child(t!("problem_report.folder_failed").to_string())
                                .child(
                                    div()
                                        .font_family(design::mono())
                                        .text_size(design::t_body_step_px(cx, -2.))
                                        .debug_selector(|| "report-location".into())
                                        .children(footer::location(d)),
                                ),
                        )
                    })
                    .child(self.footer(d, width, cx));
            }
            Layer::Preview | Layer::PreviewPicture(_) => {
                root = root.child(self.preview(d, width, cx))
            }
        }
        root
    }
}

/// The first line is already in the facts budget. Measure additional lines in the
/// same face, language and inner width used by the disclosure.
fn privacy_wrap_height(width: f32, cx: &App) -> f32 {
    let message = t!("problem_report.privacy");
    let mut wrapper = cx.text_system().line_wrapper(
        font(design::ui_font()),
        design::t_body_step_px(cx, DISCLOSURE_STEP),
    );
    let wraps = wrapper
        .wrap_line(
            &[LineFragment::Text { text: &message }],
            px((width - 40.).max(1.)),
        )
        .count();
    DISCLOSURE_LINE * wraps as f32
}

/// The editor has a fixed outer height. Count soft wraps as well as explicit line breaks.
fn message_height(words: &str, width: f32, cx: &App) -> f32 {
    let mut wrapper = cx
        .text_system()
        .line_wrapper(font(design::mono()), design::t_body(cx));
    let mut rows = 0;
    for text in words.split('\n') {
        rows += 1 + wrapper
            .wrap_line(&[LineFragment::Text { text }], px((width - 66.).max(1.)))
            .take(4)
            .count();
        if rows >= 5 {
            break;
        }
    }
    20. + 20. * rows.clamp(2, 5) as f32
}

/// Preserve the palette hue while ensuring small text is readable on its actual surface.
fn readable(color: u32, surface: u32) -> u32 {
    design::rgb_to_u32(crate::contrast::lift_to_contrast(
        design::u32_to_rgb(color),
        design::u32_to_rgb(surface),
        4.5,
    ))
}

/// Custom buttons keep their padding when the theme raises the line height.
fn button_height(cx: &App, target: f32, line: f32) -> f32 {
    target - (design::fit_h_value(cx, line, line, 0.) - line).max(0.)
}

/// A common baseline for labels and controls.
fn row() -> Div {
    div().flex().items_center()
}

/// Use the same small, focusable action for every secondary link.
fn link(id: impl Into<ElementId>, label: String, cx: &App) -> MoonButton {
    MoonButton::new(id)
        .ghost()
        .mono(false)
        .tab_stop(true)
        .padding_x(6.)
        .size(MoonButtonSize::Custom {
            height: button_height(cx, 20., 14.),
            radius: 4.,
            font_size: design::body_font_base(cx, -1.),
            line_height: 14.,
            gap: 4.,
        })
        .text_segment(
            label,
            readable(
                MoonPalette::active(cx).accent,
                MoonPalette::active(cx).window,
            ),
            500.,
        )
}

/// Align the two editor labels and their adjacent links.
fn caption(text: String) -> Div {
    row()
        .h(px(20.))
        .mb(px(6.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// A fixed-size glyph cannot yield to a long translated label.
fn icon(path: &'static str, color: u32) -> impl IntoElement {
    svg()
        .path(path)
        .size(px(16.))
        .flex_none()
        .text_color(moon(color))
}

/// Log labels never include paths or private names.
fn source_name(source: Source) -> String {
    match source {
        Source::Terminal => t!("problem_report.terminal").to_string(),
        Source::Core(uid) => t!("problem_report.core", uid = uid).to_string(),
    }
}
