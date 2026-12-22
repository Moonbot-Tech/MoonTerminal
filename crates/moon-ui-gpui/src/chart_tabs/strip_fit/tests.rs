//! When the header's one-click groups fold, and that a row width has one answer.

use gpui::{
    Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use moon_core::config::UiThemeMode;
use moon_ui::{MoonTheme, h_flex};

use super::{StripFold, StripNeeds, StripRoom, tab_width, tabs_width};

/// A title of 200 px beside groups that take 500 px as buttons and 60 px at their narrowest.
const NEEDS: StripNeeds = StripNeeds {
    lead: 200.0,
    floor: 200.0,
    kept: 40.0,
    open: 500.0,
    tools_folded: 300.0,
    picker: 160.0,
    mark: 60.0,
};

/// The tools yield before the timeframes, the name before the title, and each boundary keeps the
/// wider form: swapping the order, or reserving nothing for the title, moves one of these answers.
#[test]
fn tools_yield_first_and_the_title_keeps_its_room() {
    for (room, fold) in [
        (900.0, StripFold::Open),
        (700.0, StripFold::Open),
        (699.0, StripFold::Tools),
        (500.0, StripFold::Tools),
        (499.0, StripFold::Both),
        (360.0, StripFold::Both),
        (359.0, StripFold::Mark),
        (100.0, StripFold::Mark),
        (99.0, StripFold::Neither),
    ] {
        assert_eq!(NEEDS.fold(room), fold, "{room}");
    }
}

/// Tabs scroll, so all but one do not take the dropdown's name from it: a strip full of tabs would
/// otherwise lose the name of the tool in hand on any width.
#[test]
fn many_tabs_leave_the_dropdown_its_name() {
    let tabs = StripNeeds {
        lead: 4000.0,
        floor: 90.0,
        kept: 30.0,
        ..NEEDS
    };
    assert_eq!(tabs.fold(1200.0), StripFold::Both);
    assert_eq!(tabs.fold(249.0), StripFold::Mark);
}

/// A host's row reduced to what the measurement sees: the yielding slot, the foldable part drawn
/// in the width of its form, a rigid neighbour, and a gap between them.
struct Row {
    /// Shared with the paint callbacks, as in a host.
    room: StripRoom,
    /// Width of the whole row.
    width: f32,
    /// Whether a rule always opens the foldable part, as in a detached window; the docked strip has
    /// none and no gap either.
    ruled: bool,
    /// The form the last frame drew.
    drawn: StripFold,
    /// Frames drawn since the width was set.
    frames: usize,
}

/// Width of a rigid neighbour in [`Row`], and the row's gap.
const REST_W: f32 = 90.0;
const GAP: f32 = 8.0;

impl Render for Row {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.frames += 1;
        assert!(self.frames < 8, "{} px never settles", self.width);
        self.drawn = self.room.fold(NEEDS);
        let groups = match self.drawn {
            StripFold::Open => 480.0,
            StripFold::Tools => 280.0,
            StripFold::Both => 140.0,
            StripFold::Mark => 40.0,
            StripFold::Neither => 0.0,
        };
        let boxed = |width: f32| {
            div()
                .flex_none()
                .w(px(width))
                .h(px(10.0))
                .into_any_element()
        };
        let rule = self.ruled.then(|| boxed(1.0));
        let children = rule
            .into_iter()
            .chain((groups > 0.0).then(|| boxed(groups)))
            .collect();
        h_flex()
            .w(px(self.width))
            .h(px(20.0))
            .when(self.ruled, |row| row.gap(px(GAP)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.room.lead(div())),
            )
            .child(
                self.room
                    .foldable(children, self.drawn, NEEDS, cx.entity(), cx),
            )
            .child(boxed(REST_W))
    }
}

/// A row settles, and on the same form whether it was wider or narrower before: laid out for real,
/// because what broke once was the layout — a part whose gap went away with its content made two
/// forms call for each other on every frame, over a band as wide as the gap.
#[gpui::test]
fn one_row_width_settles_on_one_form(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        );
    });
    for ruled in [true, false] {
        let (row, cx) = cx.add_window_view(|_, _| Row {
            room: StripRoom::default(),
            width: 1000.0,
            ruled,
            drawn: StripFold::default(),
            frames: 0,
        });
        let mut settle = |width: f32| {
            row.update(cx, |row, cx| {
                (row.width, row.frames) = (width, 0);
                cx.notify();
            });
            cx.run_until_parked();
            row.read_with(cx, |row, _| row.drawn)
        };
        let mut seen = Vec::new();
        for step in 0..450 {
            let width = 110.0 + 2.0 * step as f32;
            settle(1000.0);
            let narrowed = settle(width);
            settle(REST_W);
            assert_eq!(settle(width), narrowed, "{width}, ruled {ruled}");
            if seen.last() != Some(&narrowed) {
                seen.push(narrowed);
            }
        }
        let order = [
            StripFold::Neither,
            StripFold::Mark,
            StripFold::Both,
            StripFold::Tools,
            StripFold::Open,
        ];
        assert_eq!(seen, order, "ruled {ruled}");
    }
}

/// The first frame draws the narrow form, and the brand before a window title costs its width: a
/// title row judged by its text alone would open the groups over the brand mark.
#[test]
fn an_unmeasured_row_is_narrow_and_the_brand_counts() {
    let measured = StripRoom::default();
    assert_eq!(measured.fold(NEEDS), StripFold::Both);
    measured.0.room.set(Some(700.0));
    assert_eq!(measured.fold(NEEDS), StripFold::Open);
    measured.0.before_title.set(120.0);
    assert_eq!(measured.fold(NEEDS), StripFold::Tools);
}

/// The badge and the close button take room: a budget without either would cut the last tab as
/// soon as a coin arrived on it.
#[gpui::test]
fn a_tab_budget_counts_its_badge_and_close_button(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Dark, 1.0),
            cx,
        );
        let bare = tab_width(cx, "Main", None, false);
        let closable = tab_width(cx, "Main", None, true);
        let badged = tab_width(cx, "Main", Some("12"), true);
        assert!(bare < closable && closable < badged);
        assert!(tabs_width(cx, &[bare, closable], 8.0, 4.0) > bare + closable + 12.0);
    });
}
