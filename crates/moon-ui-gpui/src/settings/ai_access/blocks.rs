//! The drawn parts of the AI access page that belong to this computer, and the choice of the way.
//! Free functions of what they draw, so the layout probe can lay each out without a Backend.

use gpui::prelude::FluentBuilder as _;
use gpui::*;
use moon_ui::{
    MoonCheckbox, MoonDisclosure, MoonDisclosureDirection, MoonGroupBox, MoonPalette,
    MoonSelectableCard, h_flex, rgba_from, v_flex,
};
use rust_i18n::t;

use crate::backend::ai_apps::AppState;
use crate::backend::ai_switch::AiWay;
use crate::design;
use crate::settings::common::{floored_checkbox, group_title, prose};

/// Width the columns of an application's row start from, unscaled and font-scaled: its name, its
/// state, and its buttons, where the longest single one fits in most languages and so leaves the
/// states of all rows in one line.
const NAME_W: f32 = 190.0;
const STATE_W: f32 = 190.0;
const BUTTONS_W: f32 = 120.0;
/// Width a card of the choice, the question and a core's tick start from, the same way.
const CARD_W: f32 = 230.0;
const QUESTION_W: f32 = 300.0;
const TICK_W: f32 = 180.0;

/// How a state reads at a glance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Quiet,
    Good,
    /// The user has something to do.
    Attention,
    Bad,
}

/// The tone of an application's state.
pub(crate) fn tone(state: &AppState) -> Tone {
    match state {
        AppState::Busy | AppState::Absent | AppState::Unknown => Tone::Quiet,
        AppState::Connected | AppState::Read(_) => Tone::Good,
        AppState::Confirm
        | AppState::Restart
        | AppState::RestartToLeave
        | AppState::Elsewhere(_)
        | AppState::Foreign => Tone::Attention,
        AppState::Failed(_) => Tone::Bad,
    }
}

/// The caption of the connect button in this state, and whether it is the row's main action.
pub(super) fn connect_label(state: &AppState) -> (String, bool) {
    match state {
        AppState::Elsewhere(_) => (t!("ai_access.connect_this").to_string(), true),
        AppState::Confirm | AppState::Connected | AppState::Read(_) => {
            (t!("ai_access.connect_again").to_string(), false)
        }
        _ => (t!("ai_access.connect").to_string(), true),
    }
}

/// One muted line.
pub(super) fn muted(text: String, cx: &App) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .text_color(rgba_from(MoonPalette::active(cx).text_muted, 1.0))
        .child(text)
        .into_any_element()
}

/// Buttons side by side, wrapping.
pub(super) fn buttons(buttons: impl IntoIterator<Item = AnyElement>, cx: &App) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .gap(design::ui_px(cx, 8.0))
        .children(buttons)
        .into_any_element()
}

/// A box of the page.
fn card(id: &'static str) -> MoonGroupBox {
    MoonGroupBox::new(id).padding(14.0).gap(10.0)
}

/// One of the two ways, as a card to pick.
///
/// Args:
///     cores: How many cores AI clients see this way; `None` while the station was not read.
pub(super) fn way_card(
    way: AiWay,
    selected: bool,
    disabled: bool,
    cores: Option<usize>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let (id, title, works) = match way {
        AiWay::Station => (
            "ai-way-station",
            t!("ai_access.way.station"),
            t!("ai_access.way.station_works"),
        ),
        AiWay::Computer => (
            "ai-way-computer",
            t!("ai_access.way.computer"),
            t!("ai_access.way.computer_works"),
        ),
    };
    let cores = cores.map(|n| match way {
        AiWay::Station => t!("ai_access.way.station_cores", n = n).to_string(),
        AiWay::Computer => t!("ai_access.way.computer_cores", n = n).to_string(),
    });
    let quiet = rgba_from(MoonPalette::active(cx).text_muted, 1.0);
    let text = |part: &str, text: String| prose(format!("{id}-{part}"), text, false, cx).w_full();
    let lines = v_flex()
        .w_full()
        .min_w_0()
        .gap(design::ui_px(cx, 4.0))
        .child(text("title", title.to_string()).font_weight(FontWeight::SEMIBOLD))
        .child(text("works", works.to_string()).text_color(quiet))
        .children(cores.map(|line| text("cores", line).text_color(quiet)));
    div()
        .debug_selector(move || id.to_string())
        .flex_grow(1.0)
        .flex_shrink_1()
        .flex_basis(design::font_w_px(cx, CARD_W))
        .max_w_full()
        .child(
            MoonSelectableCard::new(id)
                .selected(selected)
                .disabled(disabled)
                .on_click(on_click)
                .child(lines),
        )
        .into_any_element()
}

/// The box of the choice: the two cards and the lines under them.
pub(super) fn way_box(cards: [AnyElement; 2], under: Vec<AnyElement>, cx: &App) -> AnyElement {
    card("ai-way")
        .child(group_title(t!("ai_access.way.title").to_string(), cx))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .items_stretch()
                .gap(design::ui_px(cx, 12.0))
                .children(cards),
        )
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap(design::ui_px(cx, 8.0))
                .children(under),
        )
        .into_any_element()
}

/// One application of the list.
pub(crate) struct AppLine {
    /// Names the row's elements.
    pub(crate) id: String,
    pub(crate) name: String,
    /// A caption under the name.
    pub(crate) note: Option<String>,
    pub(crate) state: String,
    pub(crate) tone: Tone,
}

impl AppLine {
    /// The row: the name, the state in a column of its own, the buttons at the right edge.
    pub(crate) fn draw(self, buttons: Vec<AnyElement>, cx: &App) -> AnyElement {
        let p = MoonPalette::active(cx);
        let color = match self.tone {
            Tone::Quiet => p.text_muted,
            Tone::Good => p.green_text,
            Tone::Attention => p.amber,
            Tone::Bad => p.red_text,
        };
        let id = self.id;
        let name = prose(format!("ai-app-{id}-name"), self.name, false, cx)
            .font_weight(FontWeight::SEMIBOLD);
        let note = self.note.map(|note| {
            div()
                .w_full()
                .min_w_0()
                .text_size(design::t_caption(cx))
                .text_color(rgba_from(p.text_muted, 1.0))
                .child(note)
        });
        let state = prose(format!("ai-app-{id}-state"), self.state, false, cx)
            .flex_grow(1.0)
            .flex_shrink_1()
            .flex_basis(design::font_w_px(cx, STATE_W))
            .max_w_full()
            .text_color(rgba_from(color, 1.0));
        // The buttons keep the right edge; where the rest has no room side by side, the state goes
        // under the name.
        h_flex()
            .debug_selector(move || format!("ai-app-{id}"))
            .w_full()
            .min_w_0()
            .items_center()
            .gap(design::ui_px(cx, 12.0))
            .py(design::ui_px(cx, 8.0))
            .border_t_1()
            .border_color(rgba_from(p.border, 1.0))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap_x(design::ui_px(cx, 12.0))
                    .gap_y(design::ui_px(cx, 2.0))
                    .child(
                        v_flex()
                            .flex_grow(1.0)
                            .flex_shrink_1()
                            .flex_basis(design::font_w_px(cx, NAME_W))
                            .max_w_full()
                            .min_w_0()
                            .gap(design::ui_px(cx, 2.0))
                            .child(name)
                            .children(note),
                    )
                    .child(state),
            )
            .child(
                h_flex()
                    .flex_none()
                    .justify_end()
                    .min_w(design::font_w_px(cx, BUTTONS_W))
                    .gap(design::ui_px(cx, 8.0))
                    .children(buttons),
            )
            .into_any_element()
    }
}

/// The box of the applications.
pub(super) fn apps_box(lines: Vec<AnyElement>, cx: &App) -> AnyElement {
    card("ai-apps")
        .child(group_title(t!("ai_access.apps").to_string(), cx))
        .child(v_flex().w_full().min_w_0().children(lines))
        .into_any_element()
}

/// The question to start with, and its button.
pub(crate) fn question_box(question: String, copy: AnyElement, cx: &App) -> AnyElement {
    card("ai-question")
        .child(group_title(t!("ai_access.ask").to_string(), cx))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .items_center()
                .gap(design::ui_px(cx, 10.0))
                .child(
                    prose("ai-question-text".to_string(), question, false, cx)
                        .flex_grow(1.0)
                        .flex_shrink_1()
                        .flex_basis(design::font_w_px(cx, QUESTION_W))
                        .max_w_full(),
                )
                .child(div().flex_none().child(copy)),
        )
        .into_any_element()
}

/// A folded part of the page: its title, what it holds at the right, and its content once opened.
pub(super) fn fold(
    id: &'static str,
    title: String,
    right: String,
    content: Option<AnyElement>,
    on_toggle: impl Fn(&(), &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let quiet = rgba_from(MoonPalette::active(cx).text_muted, 1.0);
    let toggle = std::rc::Rc::new(on_toggle);
    let on_caret = toggle.clone();
    let caret =
        MoonDisclosure::button(SharedString::from(format!("{id}-caret")), content.is_some())
            .direction(MoonDisclosureDirection::RightDown)
            .size(design::DISCLOSURE_GLYPH)
            .box_size(design::DISCLOSURE_BOX)
            .on_toggle(move |_, window, cx| on_caret(&(), window, cx));
    // Kept whole: a content-sized text in a row is painted from its min-content measure, one word a
    // line.
    let whole = |part: &'static str, text: String| {
        div()
            .debug_selector(move || format!("{id}-{part}"))
            .flex_none()
            .whitespace_nowrap()
            .child(text)
    };
    let head = h_flex()
        .id(SharedString::from(format!("{id}-head")))
        .debug_selector(move || format!("{id}-head"))
        .w_full()
        .min_w_0()
        .flex_wrap()
        .items_center()
        .gap(design::ui_px(cx, 8.0))
        .cursor_pointer()
        .on_click(move |_, window, cx| toggle(&(), window, cx))
        .child(caret)
        .child(whole("title", title))
        .child(whole("right", right).ml_auto().text_color(quiet));
    MoonGroupBox::new(id)
        .padding(10.0)
        .gap(8.0)
        .child(head)
        .when_some(content, |group, content| group.child(content))
        .into_any_element()
}

/// One core's tick, or the tick of all of them, `partial` when only some are on.
pub(super) fn core_tick(
    id: &str,
    label: String,
    checked: bool,
    partial: bool,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let checkbox = MoonCheckbox::new(SharedString::from(id.to_owned()))
        .checked(checked)
        .indeterminate(partial)
        .label(label.clone())
        .on_change(on_change);
    floored_checkbox(id, &label, checkbox, cx)
}

/// The ticks, as many in a row as fit, under the tick of all.
pub(super) fn core_ticks(all: AnyElement, each: Vec<AnyElement>, cx: &App) -> AnyElement {
    let each = each.into_iter().map(|tick| {
        div()
            .w(design::font_w_px(cx, TICK_W))
            .max_w_full()
            .child(tick)
    });
    v_flex()
        .w_full()
        .min_w_0()
        .gap(design::ui_px(cx, 8.0))
        .child(all)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .gap_x(design::ui_px(cx, 12.0))
                .gap_y(design::ui_px(cx, 8.0))
                .children(each),
        )
        .into_any_element()
}

/// One thing to give an application set up by hand: what it is, its value where it is short enough
/// to read, and the button that hands it over.
pub(crate) fn other_line(
    id: &'static str,
    label: String,
    value: Option<String>,
    button: AnyElement,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let value = value.map(|value| {
        div()
            .w_full()
            .min_w_0()
            .font_family(design::mono())
            .text_size(design::t_caption(cx))
            .text_color(rgba_from(p.text_muted, 1.0))
            .child(value)
    });
    h_flex()
        .debug_selector(move || format!("ai-other-{id}"))
        .w_full()
        .min_w_0()
        .items_center()
        .gap(design::ui_px(cx, 12.0))
        .py(design::ui_px(cx, 6.0))
        .border_t_1()
        .border_color(rgba_from(p.border, 1.0))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(design::ui_px(cx, 2.0))
                .child(prose(format!("ai-other-{id}-label"), label, false, cx))
                .children(value),
        )
        .child(div().flex_none().child(button))
        .into_any_element()
}
