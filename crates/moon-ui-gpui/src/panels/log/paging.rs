//! Walking a day-sized log file in the Log tab, one window at a time.
//!
//! A named file used to be its last [`VIEW_LIMIT`] lines and nothing else, which was enough for the
//! hours a live copy holds and useless for a whole day pulled from a core's server: the morning was
//! on disk and out of reach. The window now moves — a screen earlier, a screen later, or straight
//! to a time of day — over an index built once when the file is opened
//! ([`moon_core::applog::pager`]), so a move costs a seek and parses only the lines it shows.

use super::*;
use moon_core::applog::pager::{self, FilePager};
use moon_core::db::ReportAxisLoad;
use moon_ui::MoonButton;

/// Width of the time field: room for `HH:MM:SS` and the clear button.
const TIME_FIELD_W: f32 = 96.0;

/// Where the window of a named file should move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PageTarget {
    Earlier,
    Later,
    /// The first line at or after this `HH:MM:SS`.
    Clock([u8; 8]),
}

/// The window of a named log file the panel currently shows.
#[derive(Default)]
pub(super) struct FilePage {
    pager: Option<FilePager>,
    pub(super) clock: Option<(u64, moon_core::db::ReportAxis)>,
    /// Zero-based line the window starts at.
    first: usize,
    lines: Vec<LogLine>,
}

impl FilePage {
    /// Opens `name` at its tail, which is where a log is read from.
    pub(super) fn open(&mut self, name: &str) {
        let pager = FilePager::open(name);
        self.first = tail_start(pager.total());
        self.lines = pager.read(self.first, VIEW_LIMIT);
        self.pager = Some(pager);
    }

    /// The lines of the current window, oldest first.
    pub(super) fn lines(&self) -> &[LogLine] {
        &self.lines
    }

    /// Lines the file had when it was opened.
    pub(super) fn total(&self) -> usize {
        self.pager.as_ref().map_or(0, FilePager::total)
    }

    /// Day the open file's lines belong to, or empty when none is open.
    pub(super) fn date(&self) -> &str {
        self.pager.as_ref().map_or("", FilePager::date)
    }

    /// Moves the window and reads it; returns whether it moved.
    pub(super) fn seek(&mut self, target: PageTarget) -> bool {
        let Some(pager) = self.pager.as_ref() else {
            return false;
        };
        let total = pager.total();
        let first = match target {
            PageTarget::Earlier | PageTarget::Later => {
                step(self.first, self.lines.len(), total, target)
            }
            // A time after the day's last line shows the tail rather than an empty window.
            PageTarget::Clock(clock) => match pager.line_at(&clock) {
                line if line >= total => tail_start(total),
                line => line,
            },
        };
        if first == self.first {
            return false;
        }
        self.first = first;
        self.lines = pager.read(first, VIEW_LIMIT);
        true
    }

    /// One-based numbers of the first and last line shown, and the file's line count.
    pub(super) fn range(&self) -> (usize, usize, usize) {
        (
            self.first + usize::from(!self.lines.is_empty()),
            self.first + self.lines.len(),
            self.total(),
        )
    }

    /// Whether lines exist before the window.
    pub(super) fn has_earlier(&self) -> bool {
        self.first > 0
    }

    /// Whether lines exist after the window.
    pub(super) fn has_later(&self) -> bool {
        self.first + self.lines.len() < self.total()
    }
}

/// A named page and the identity of the request allowed to replace it.
#[derive(Default)]
pub(super) struct NamedPage {
    pub(super) page: FilePage,
    loaded: Option<String>,
    pending: Option<String>,
    generation: u64,
}

impl NamedPage {
    /// Returns whether the page on screen belongs to the requested file.
    pub(super) fn shows(&self, name: &str) -> bool {
        self.loaded.as_deref() == Some(name)
    }

    /// Starts a new index request unless this file is already loaded or pending.
    pub(super) fn request(
        &mut self,
        name: &str,
        core: Option<u64>,
        executor: &BackgroundExecutor,
    ) -> Option<(u64, Task<FilePage>)> {
        if self.shows(name) || self.pending.as_deref() == Some(name) {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        self.pending = Some(name.to_owned());
        let name = name.to_owned();
        let opened = executor.spawn(async move {
            let mut page = FilePage::default();
            page.open(&name);
            page.clock = core.map(|uid| {
                let axis = moon_core::db::open_reader()
                    .and_then(|conn| {
                        moon_core::db::ReportAxis::load(&conn, &jiff::tz::TimeZone::UTC)
                    })
                    .unwrap_or_default();
                (uid, axis)
            });
            page
        });
        Some((self.generation, opened))
    }

    /// Forgets cache ownership without discarding the page while its replacement is pending.
    pub(super) fn invalidate(&mut self) {
        self.loaded = None;
        self.pending = None;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Installs only the latest requested index and its tail.
    pub(super) fn publish(&mut self, generation: u64, page: FilePage) -> bool {
        if generation != self.generation || self.pending.is_none() {
            return false;
        }
        self.loaded = self.pending.take();
        self.page = page;
        true
    }
}

/// Invert row display for a clock jump. The displayed calendar date can differ from the
/// file's core-local date; try neighboring days and retain the instant owned by this file.
fn stored_clock(
    shown: [u8; 8],
    date: &str,
    zone: &jiff::tz::TimeZone,
    file_seconds: impl Fn(i64) -> i64,
) -> [u8; 8] {
    use jiff::civil::{Date, Time};
    use jiff::tz::{AmbiguousOffset, Offset};

    let Ok(file_day) = Date::strptime("%Y-%m-%d", date) else {
        return shown;
    };
    let Ok(time) = Time::strptime("%H:%M:%S", std::str::from_utf8(&shown).unwrap_or("")) else {
        return shown;
    };
    for day in [
        Some(file_day),
        file_day.yesterday().ok(),
        file_day.tomorrow().ok(),
    ]
    .into_iter()
    .flatten()
    {
        let local = day.to_datetime(time);
        // Earliest, then latest: a repeated fall-back clock offers both of its instants.
        let offsets = match zone.to_ambiguous_timestamp(local).offset() {
            AmbiguousOffset::Unambiguous { offset } => [Some(offset), None],
            AmbiguousOffset::Fold { before, after } => [Some(before), Some(after)],
            AmbiguousOffset::Gap { .. } => [None, None],
        };
        for offset in offsets.into_iter().flatten() {
            let Ok(instant) = offset.to_timestamp(local) else {
                continue;
            };
            if let Ok(stamp) = jiff::Timestamp::from_second(file_seconds(instant.as_second()))
                && Offset::UTC.to_datetime(stamp).date() == file_day
            {
                let mut clock = [0; 8];
                clock.copy_from_slice(
                    Offset::UTC
                        .to_datetime(stamp)
                        .strftime("%H:%M:%S")
                        .to_string()
                        .as_bytes(),
                );
                return clock;
            }
        }
    }
    shown
}

/// First line of the window that ends at the file's last line.
fn tail_start(total: usize) -> usize {
    total.saturating_sub(VIEW_LIMIT)
}

/// Where a one-screen step lands, given the window's start, its length and the file's line count.
///
/// A step never leaves the file: earlier stops at the first line, later stops where nothing is
/// left to show, and both return the current start when there is nowhere to go.
fn step(first: usize, shown: usize, total: usize, target: PageTarget) -> usize {
    match target {
        PageTarget::Earlier => first.saturating_sub(VIEW_LIMIT),
        PageTarget::Later if first + shown < total => first + shown,
        PageTarget::Later | PageTarget::Clock(_) => first,
    }
}

impl LogPanel {
    /// Moves the shown window of the selected file and puts the list where reading continues.
    ///
    /// A move stops tail following: the list would otherwise be pulled back to the bottom of every
    /// window, and after a jump to a time the line asked for is the window's FIRST. Stepping earlier
    /// lands on the bottom of the earlier screen, which is where the eye left the one after it.
    pub(super) fn move_file_page(&mut self, target: PageTarget, cx: &mut Context<Self>) {
        if !self.shows_selected_page(cx) || !self.named_page.page.seek(target) {
            return;
        }
        self.live = false;
        self.scroll_pause = false;
        self.scroll_gen = self.scroll_gen.wrapping_add(1);
        let backend = self.backend.clone();
        self.reload_rows(backend.read(cx), cx);
        let rows = self.buf.visible();
        if rows > 0 {
            let (row, strategy) = match target {
                PageTarget::Earlier => (rows - 1, ScrollStrategy::Bottom),
                PageTarget::Later | PageTarget::Clock(_) => (0, ScrollStrategy::Top),
            };
            self.scroll.scroll_to_item(row, strategy);
        }
        cx.notify();
    }

    /// Jumps to the time typed into the time field; anything that is not a time of day moves nothing.
    ///
    /// The time is read the way the rows show theirs — in the selected display zone — and turned
    /// into the file's own clock before the search.
    pub(super) fn jump_to_typed_time(&mut self, cx: &mut Context<Self>) {
        let typed = self.page_time.read(cx).value().to_string();
        let Some(shown) = pager::parse_clock(&typed) else {
            return;
        };
        let backend = self.backend.read(cx);
        let zone = moon_core::util::display_time::zone_or_utc(backend.header_clock_zone());
        let clock = stored_clock(shown, self.named_page.page.date(), &zone, |utc| {
            self.named_page
                .page
                .clock
                .as_ref()
                .map_or(utc, |(uid, axis)| axis.from_utc(utc, *uid))
        });
        self.move_file_page(PageTarget::Clock(clock), cx);
    }

    /// The paging controls of a named file that holds more than one screen, or nothing.
    ///
    /// A file that fits the view whole needs none: every line of it is already in the list.
    pub(super) fn page_controls(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let page = &self.named_page.page;
        if !self.shows_selected_page(cx) || page.total() <= VIEW_LIMIT {
            return None;
        }
        let p = MoonPalette::active(cx);
        let (from, to, total) = page.range();
        let step_button = |id: &'static str, label: String, enabled: bool, target: PageTarget| {
            MoonButton::new(id)
                .variant(MoonButtonVariant::Soft)
                .size(MoonButtonSize::density(cx))
                .label(label)
                .disabled(!enabled)
                .on_click(cx.listener(move |this, _, _, cx| this.move_file_page(target, cx)))
                .render()
        };
        Some(
            h_flex()
                .flex_none()
                .gap_2()
                .items_center()
                .child(step_button(
                    "log-page-earlier",
                    t!("log.page.earlier").to_string(),
                    page.has_earlier(),
                    PageTarget::Earlier,
                ))
                .child(step_button(
                    "log-page-later",
                    t!("log.page.later").to_string(),
                    page.has_later(),
                    PageTarget::Later,
                ))
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::design::t_body(cx))
                        .text_color(rgb(p.text_muted))
                        .child(
                            t!("log.page.range", from = from, to = to, total = total).to_string(),
                        ),
                )
                .child(
                    div()
                        .id("log-page-time-tip")
                        .flex_none()
                        .w(crate::design::ui_px(cx, TIME_FIELD_W))
                        .tooltip(crate::panels::common::text_tooltip(
                            t!("log.page.time_tip").to_string(),
                        ))
                        .child(
                            MoonInput::new("log-page-time")
                                .state(&self.page_time)
                                .placeholder(t!("log.page.time").to_string())
                                .size(crate::design::INPUT_SIZE)
                                .cleanable(true),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests;
