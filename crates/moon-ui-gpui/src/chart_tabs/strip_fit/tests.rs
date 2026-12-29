//! When the header's one-click groups fold, and that a row width has one answer.

use gpui::{
    Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use moon_core::config::UiThemeMode;
use moon_ui::{MoonTheme, h_flex};

use super::{StripFold, StripNeeds, StripRoom, tab_width, tabs_width};

/// An empty block and a shortcut-only block must fit without inventing a Main tab.
#[gpui::test]
fn short_strips_reserve_only_the_tabs_they_have(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        );
        let tabs = [tab_width(app, "+", None, false)];
        for shown in [&tabs[..0], &tabs[..]] {
            let needs = StripNeeds::beside_tabs(shown, 8., 4., &Default::default(), app);
            assert_eq!(needs.floor, tabs_width(app, shown, 8., 4.));
        }
    });
}

/// At the minimum chart width the tool name must yield before the add-tab shortcut.
#[gpui::test]
fn minimum_strip_keeps_add_tab(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        );
        let tabs = [
            tab_width(app, "Main", None, false),
            tab_width(app, "+", None, false),
        ];
        let total = |tabs: &[f32]| tabs_width(app, tabs, 8., 4.);
        let needs = StripNeeds::beside_tabs(&tabs, 8., 4., &Default::default(), app);
        let width = crate::chart_tabs::CHART_SLOT_SIZE.0;
        // At the minimum chart width, vary the rigid neighbours as Lite does. Cover the
        // narrow band where Main alone fits beside the name, and the same edge for the mark.
        let pair = total(&tabs);
        for (face, expected) in [
            (needs.picker, StripFold::Mark),
            (needs.mark, StripFold::Neither),
        ] {
            let fixed = width - pair - face + 1.;
            let room = width - fixed;
            assert!(room >= total(&tabs[..1]) + face);
            assert_eq!(needs.fold(room), expected, "room={room}, needs={needs:?}");
        }
        assert_eq!(needs.fold(pair + needs.picker), StripFold::Both);
        assert_eq!(needs.fold(pair + needs.mark), StripFold::Mark);
    });
}

/// Render the real tabs with enough neighbouring chrome for Main and the named
/// tool to fit by themselves. A missing shortcut reservation sends the click to overflow.
struct AddTabProbe {
    room: StripRoom,
    clicked: Option<usize>,
}

impl Render for AddTabProbe {
    /// Hold the right section fixed while the production fold settles.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui::InteractiveElement;
        use moon_ui::{MoonPalette, MoonTabItem, MoonTabStrip};
        let tabs = [
            tab_width(cx, "Main", None, false),
            tab_width(cx, "+", None, false),
        ];
        let needs = StripNeeds::beside_tabs(&tabs, 8., 4., &Default::default(), cx);
        let width = crate::chart_tabs::CHART_SLOT_SIZE.0;
        let right = width - tabs_width(cx, &tabs[..1], 8., 4.) - needs.picker - 2.;
        let fold = self.room.fold(needs);
        let tool = match fold {
            StripFold::Mark => needs.mark,
            StripFold::Neither => 0.,
            _ => needs.picker,
        };
        let target = cx.entity();
        let strip = MoonTabStrip::new("tab-probe")
            .padding_left(8.)
            .gap(4.)
            .overflow_menu(true)
            .items(vec![
                MoonTabItem::new("Main").selected(true).closable(false),
                MoonTabItem::new("+").closable(false),
            ])
            .on_click(move |ix, _, _, app| target.update(app, |probe, _| probe.clicked = Some(ix)));
        let strip = crate::design::chrome_tab_strip(strip, MoonPalette::active(cx), window, cx);
        h_flex()
            .w(px(width))
            .h(crate::design::tab_strip_h(cx))
            .child(
                div()
                    .debug_selector(|| "tab-slot".into())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.room.lead(strip)),
            )
            .child(self.room.foldable(
                vec![div().flex_none().w(px(tool)).h_full().into_any_element()],
                fold,
                needs,
                cx.entity(),
                cx,
            ))
            .child(div().flex_none().w(px(right)).h_full())
    }
}

/// Check the actual shortcut hit target alongside Main at the minimum slot width.
#[gpui::test]
fn minimum_strip_keeps_add_tab_clickable(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    cx.update(|app| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.),
            app,
        )
    });
    let (probe, visual) = cx.add_window_view(|_, _| AddTabProbe {
        room: StripRoom::default(),
        clicked: None,
    });
    let slot = visual.debug_bounds("tab-slot").expect("visible tabs");
    let offset = visual.update(|_, app| {
        let main = tab_width(app, "Main", None, false);
        let add = tab_width(app, "+", None, false);
        assert!(
            slot.size.width >= px(tabs_width(app, &[main, add], 8., 4.)),
            "{slot:?}"
        );
        px(8. + main + 4. + add / 2.)
    });
    visual.simulate_click(
        gpui::point(slot.left() + offset, slot.center().y),
        gpui::Modifiers::none(),
    );
    assert_eq!(probe.read_with(visual, |probe, _| probe.clicked), Some(1));
}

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
