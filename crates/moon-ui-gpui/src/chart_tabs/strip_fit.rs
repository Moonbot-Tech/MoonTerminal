//! Fitting the timeframe and drawing-tool buttons into a chart host's header row.
//!
//! Both hosts — the docked tab strip and a detached window's header — carry the same two groups of
//! one-click buttons. They are the only part of the row that yields: the tabs (or the window
//! title), the market search and the popup buttons keep their room, and when it runs out a group
//! folds into the ONE button that already does its job.
//!
//! # What goes first
//!
//! 1. **the drawing tools** fold into the tool dropdown. They are the wider group, and folded they
//!    lose the least: the dropdown names the tool in hand and is one press away from every other;
//! 2. **the timeframes** fold into the candles button, whose popup carries the same row. A dropdown
//!    of their own would take room from the tabs on exactly the rows that have none;
//! 3. the dropdown drops to the tool's mark, and on a window narrower still it goes too: the close
//!    button and the popups of a small detached window are worth more than a tool that a hotkey or
//!    any other window takes in hand as well.
//!
//! # Why the row cannot flicker at a threshold
//!
//! The decision reads the room the foldable part and the yielding part of the row have TOGETHER.
//! Everything else in the row keeps its natural width, so that sum is the same whichever form the
//! groups are drawn in, and it is compared with widths computed from the theme and the labels —
//! never with what the current form happened to take. One row width therefore has one answer. A form
//! wider than the room is cut rather than pushed over its neighbours, so the sum stays true there
//! too.
//!
//! The room is measured while a frame is painted and used by the next one; a frame is asked for
//! only when the measurement changes the ANSWER, not when it changes the pixels.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::*;
use moon_ui::{MoonSize, h_flex};

use super::candle_popup::{self, CandlePopupHost};
use super::fig_tools::{self, FigForm};
use crate::chrome::lite::{LiteControl, LiteView};
use crate::design;

/// What a header title keeps beside the narrowest form of the tools, in font-scaled units.
const TITLE_KEPT_W: f32 = 56.0;

/// The form the two groups are drawn in, widest first: the order they yield in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum StripFold {
    /// Both groups are drawn as buttons.
    Open,
    /// The tools are the dropdown; the timeframes are buttons.
    Tools,
    /// The tools are the dropdown; the timeframes are only in the candles popup.
    ///
    /// The default, so the first frame, painted before anything was measured, is a narrow form:
    /// buttons that appear are better than tabs that are pushed aside and come back.
    #[default]
    Both,
    /// As [`Self::Both`], and the dropdown shows the tool's mark without its name.
    Mark,
    /// Neither group: not even the mark fits beside the buttons that must stay.
    Neither,
}

impl StripFold {
    /// How the drawing tools are drawn, `None` when there is no room for any form.
    pub(super) fn tools(self) -> Option<FigForm> {
        match self {
            Self::Open => Some(FigForm::Buttons),
            Self::Tools | Self::Both => Some(FigForm::Picker),
            Self::Mark => Some(FigForm::Mark),
            Self::Neither => None,
        }
    }

    /// Whether the timeframes are drawn as buttons.
    pub(super) fn shows_timeframes(self) -> bool {
        matches!(self, Self::Open | Self::Tools)
    }
}

/// Widths this frame's row needs, all in rendered pixels and independent of the form drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct StripNeeds {
    /// Natural width of the part that yields: the tabs with their overflow button, or the title
    /// text (the brand before it is measured, see [`StripRoom::title`]).
    lead: f32,
    /// What of it the dropdown leaves alone before giving up its name.
    floor: f32,
    /// What of it the mark leaves alone before it goes too.
    kept: f32,
    /// The foldable part with both groups as buttons.
    open: f32,
    /// The foldable part with the tools folded.
    tools_folded: f32,
    /// The dropdown alone.
    picker: f32,
    /// The dropdown without the tool's name.
    mark: f32,
}

impl StripNeeds {
    /// Needs of the docked strip. Its tabs scroll and have an overflow menu, so once the
    /// timeframes are folded the dropdown keeps its full face for as long as one tab is left, and
    /// its mark for as long as the overflow menu is.
    ///
    /// Args:
    ///     tabs: Natural width of the tabs, see [`tabs_width`].
    ///     first: The same with the first tab alone.
    ///     menu: The same with no tab.
    ///     lite: What this frame draws.
    ///     cx: Application context supplying fonts and scales.
    pub(super) fn beside_tabs([tabs, first, menu]: [f32; 3], lite: &LiteView, cx: &App) -> Self {
        Self::new(tabs, first, menu, lite, cx)
    }

    /// Needs of a detached window's header. Its title can only be cut, so the dropdown gives up
    /// its name first, and the mark leaves the title a few readable letters: they are also where
    /// the window is dragged by.
    ///
    /// Args:
    ///     title: Natural width of the title text.
    ///     lite: What this frame draws.
    ///     cx: Application context supplying fonts and scales.
    pub(super) fn beside_title(title: f32, lite: &LiteView, cx: &App) -> Self {
        let kept = title.min(design::font_w(cx, TITLE_KEPT_W));
        Self::new(title, title, kept, lite, cx)
    }

    /// Price the groups Lite draws; a hidden one costs nothing.
    fn new(lead: f32, floor: f32, kept: f32, lite: &LiteView, cx: &App) -> Self {
        // Each group is followed by a rule with the row's gap on both sides of it.
        let between = 1.0 + 2.0 * design::ui_value(cx, design::CHROME_GAP);
        let timeframes = if lite.shows(LiteControl::ChartCandles) {
            candle_popup::timeframes_width(cx) + between
        } else {
            0.0
        };
        let tools = |form| {
            if lite.shows(LiteControl::ChartFigTools) {
                fig_tools::fig_tools_width(form, cx) + between
            } else {
                0.0
            }
        };
        let picker = tools(FigForm::Picker);
        Self {
            lead,
            floor,
            kept,
            open: timeframes + tools(FigForm::Buttons),
            tools_folded: timeframes + picker,
            picker,
            mark: tools(FigForm::Mark),
        }
    }

    /// The widest form that fits `room`, a boundary being inclusive.
    ///
    /// Args:
    ///     room: What the yielding and the foldable parts have together.
    ///
    /// Returns:
    ///     The form to draw.
    fn fold(self, room: f32) -> StripFold {
        if room >= self.lead + self.open {
            StripFold::Open
        } else if room >= self.lead + self.tools_folded {
            StripFold::Tools
        } else if room >= self.floor + self.picker {
            StripFold::Both
        } else if room >= self.kept + self.mark {
            StripFold::Mark
        } else {
            StripFold::Neither
        }
    }
}

/// What the last painted frame measured in one host's row. Shared with the paint callbacks, which
/// outlive the render that made them.
#[derive(Clone, Default)]
pub(super) struct StripRoom(Rc<Measured>);

/// The cells behind [`StripRoom`].
#[derive(Default)]
struct Measured {
    /// Width the yielding part got.
    lead: Cell<f32>,
    /// Width of whatever stands before the title text inside the yielding part; zero for tabs.
    before_title: Cell<f32>,
    /// The yielding and the foldable parts together; `None` until a frame was painted.
    room: Cell<Option<f32>>,
}

impl StripRoom {
    /// The form this frame draws, from what the last one measured.
    pub(super) fn fold(&self, needs: StripNeeds) -> StripFold {
        let before = self.0.before_title.get();
        let needs = StripNeeds {
            lead: needs.lead + before,
            floor: needs.floor + before,
            kept: needs.kept + before,
            ..needs
        };
        self.0
            .room
            .get()
            .map_or_else(StripFold::default, |room| needs.fold(room))
    }

    /// Wrap the yielding part of the row so its width is measured. Fills the slot it stands in.
    ///
    /// Args:
    ///     part: The tab strip or the title cluster.
    pub(super) fn lead(&self, part: impl IntoElement) -> Div {
        let measured = self.0.clone();
        div()
            .relative()
            .size_full()
            .child(part)
            .child(width_probe(move |width, _| measured.lead.set(width)))
    }

    /// Measure what stands before the title text in a window's title cluster: the brand mark and
    /// its rule, whose widths are MoonUI's own.
    ///
    /// Args:
    ///     cluster: `MoonWindowFrame::title_cluster`, whose last child is the text.
    pub(super) fn title(&self, cluster: Div) -> Div {
        let measured = self.0.clone();
        cluster.on_children_prepainted(move |children, _, _| {
            if let (Some(first), Some(title)) = (children.first(), children.last()) {
                measured
                    .before_title
                    .set((title.left() - first.left()).into());
            }
        })
    }

    /// Build the foldable part of the row and measure it; it must stand after the part
    /// [`Self::lead`] wraps, which is measured first.
    ///
    /// Args:
    ///     children: The groups with their rules, in the form of `drawn`. May be empty, and the
    ///         element is still needed then, or a folded row could never open again. In a row with
    ///         a gap between its parts it must then hold at least a rule and the host must not
    ///         vary the gap: what is outside this part and the yielding one may not depend on the
    ///         form, or the two forms at a threshold call for each other on every frame.
    ///     drawn: The form `children` are in.
    ///     needs: This frame's widths.
    ///     host: Repainted when the measurement calls for another form.
    ///     cx: Application context.
    ///
    /// Returns:
    ///     A part that keeps its natural width while the row has it, and is cut when it has not.
    pub(super) fn foldable<H: Render + 'static>(
        &self,
        children: Vec<AnyElement>,
        drawn: StripFold,
        needs: StripNeeds,
        host: Entity<H>,
        cx: &App,
    ) -> Div {
        let this = self.clone();
        h_flex()
            .relative()
            .min_w_0()
            .overflow_x_hidden()
            .items_center()
            .gap(design::ui_px(cx, design::CHROME_GAP))
            .children(children)
            .child(width_probe(move |own, cx| {
                this.0.room.set(Some(this.0.lead.get() + own));
                if this.fold(needs) == drawn {
                    return;
                }
                // Deferred: a notify raised while a frame is being drawn is dropped, see
                // `stack::with_size_probe`.
                cx.defer(move |app| host.update(app, |_, cx| cx.notify()));
            }))
    }
}

/// An invisible layer that reports the width of the `relative` element it is a child of.
///
/// Args:
///     report: Called with that width, in rendered pixels, each time the element is painted.
fn width_probe(report: impl FnOnce(f32, &mut App) + 'static) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, _, cx| report(bounds.size.width.into(), cx),
    )
    .absolute()
    .size_full()
}

/// The two groups in the form `fold`, as sections of the host's row.
///
/// The timeframes belong to the candles control: a set that hides the candles button hides them
/// too, and folding leaves them where that button keeps them.
///
/// Args:
///     host: The chart host.
///     lite: What this frame draws.
///     fold: The form to draw.
///     prefix: The host's element-id prefix, empty for the docked strip.
///     timeframes_id: Element id of the timeframe row.
///     cx: Host context.
///
/// Returns:
///     The sections, `None` where a group is hidden or folded away.
pub(super) fn sections<H: CandlePopupHost>(
    host: &H,
    lite: &LiteView,
    fold: StripFold,
    prefix: &'static str,
    timeframes_id: &'static str,
    cx: &mut Context<H>,
) -> [Option<AnyElement>; 2] {
    let timeframes =
        (fold.shows_timeframes() && lite.shows(LiteControl::ChartCandles)).then(|| {
            let row = candle_popup::render_timeframes(host, timeframes_id, cx);
            lite.mark(LiteControl::ChartCandles, row, cx)
        });
    let tools = fold
        .tools()
        .filter(|_| lite.shows(LiteControl::ChartFigTools))
        .map(|form| {
            let tools = fig_tools::render_fig_tools(host, prefix, form, cx);
            lite.mark(LiteControl::ChartFigTools, tools, cx)
        });
    [timeframes, tools]
}

/// `MoonTabStrip`'s side padding and inner gap of one tab, in design units.
const TAB_PAD: f32 = 8.0;
/// The end padding of a closable tab and the size of its close button.
const TAB_CLOSE_PAD: f32 = 5.0;
const TAB_CLOSE: f32 = 16.0;

/// Natural width of one tab as `MoonTabStrip` draws it.
///
/// The strip scrolls its tabs instead of reporting how much room they want, so its geometry
/// (`moon/tab.rs`, `render_moon_tab`) is repeated here. Rounded up throughout: a pixel too many
/// folds a group early, a pixel too few cuts a tab.
///
/// Args:
///     cx: Application context supplying fonts and scales.
///     label: Tab label.
///     badge: Unread count shown after the label.
///     closable: Whether the tab carries its close button.
pub(super) fn tab_width(cx: &App, label: &str, badge: Option<&str>, closable: bool) -> f32 {
    let label_size = if moon_ui::MoonTheme::active_tokens(cx).tier() == MoonSize::Xs {
        12.0
    } else {
        10.0
    };
    let ui = |value: f32| design::ui_value(cx, value);
    let text = design::ui_text_width(cx, label, label_size, 600.0, true).ceil();
    let badge = badge.map_or(0.0, |count| {
        let m = MoonSize::Xs.control_metrics();
        let digits = design::ui_text_width_zoomed(cx, count, m.font_size, 600.0, true).ceil();
        // The Xs badge pads by 4/13 of its line height and is never narrower than it.
        (digits + 2.0 * ui(m.line_height * 4.0 / 13.0)).max(ui(m.line_height)) + ui(TAB_PAD)
    });
    let end = if closable {
        ui(TAB_PAD) + ui(TAB_CLOSE) + ui(TAB_CLOSE_PAD)
    } else {
        ui(TAB_PAD)
    };
    ui(TAB_PAD) + text + badge + end
}

/// Natural width of the whole tab strip: its tabs, the padding and gaps the strip is given, and
/// the overflow button at its end.
///
/// Args:
///     cx: Application context supplying the UI scale.
///     tabs: Widths from [`tab_width`].
///     padding: The strip's own left padding, in rendered pixels.
///     gap: The strip's gap between tabs, in rendered pixels.
pub(super) fn tabs_width(cx: &App, tabs: &[f32], padding: f32, gap: f32) -> f32 {
    let gaps = gap * tabs.len().saturating_sub(1) as f32;
    let m = MoonSize::Xs.control_metrics();
    let overflow = design::ui_value(cx, m.height.max(m.font_size + 2.0 * m.pad_x));
    padding + tabs.iter().sum::<f32>() + gaps + overflow
}

/// The form each group's DOCKED strip drew last, for the «Controls display» popup: its pictures
/// must show what the strip shows, and the popup belongs to the window header, which has no other
/// way to know. Written only on a change.
#[derive(Default)]
struct DrawnFolds(HashMap<String, StripFold>);

impl Global for DrawnFolds {}

/// Record the form `group`'s docked strip draws this frame.
pub(super) fn note_drawn(group: &str, fold: StripFold, cx: &mut App) {
    if drawn(group, cx) != fold {
        cx.default_global::<DrawnFolds>()
            .0
            .insert(group.to_string(), fold);
    }
}

/// The form `group`'s docked strip drew last.
pub(super) fn drawn(group: &str, cx: &App) -> StripFold {
    cx.try_global::<DrawnFolds>()
        .and_then(|folds| folds.0.get(group).copied())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
