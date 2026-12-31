//! The shared button face for a placed block, a library card or a button row.
//! A preview receives no Target, so even keyboard activation cannot reach the live route.

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::presets::library::{Button, ButtonColor, ButtonIcon, LibraryId, OwnBlock};
use moon_ui::{MoonPalette, MoonTone, h_flex, v_flex};
use rust_i18n::t;
use std::{cell::Cell, rc::Rc};

use crate::{
    Backend, design,
    panels::{
        common::LiveTip,
        instance::{BlockCx, own::slots},
    },
    problem_report::covers,
    shell::own_button::{self, Activation, ButtonState},
};

/// The panel keeps the original press through GPUI's repaint between down and click.
#[derive(Clone)]
pub(crate) struct Input {
    focus: FocusHandle,
    panel_focus: FocusHandle,
    down: Rc<Cell<Option<(LibraryId, Activation)>>>,
}

impl Input {
    /// Only Tab reaches the command. A pointer press leaves shortcuts with the panel.
    pub(crate) fn new(panel_focus: FocusHandle, cx: &App) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            panel_focus,
            down: Rc::default(),
        }
    }

    /// Covering a tab or detaching it cancels any in-flight pointer activation.
    pub(crate) fn cancel(&self) {
        self.down.take();
    }
}

/// The release rechecks the exact address that produced the painted activation.
#[derive(Clone)]
pub(crate) enum Placement {
    Panel {
        block: BlockCx,
        panel: EntityId,
    },
    Row {
        group: String,
        row: moon_core::config::presets::sections::bars::BarId,
        place: String,
    },
}

/// A capability belongs to a visible live instance, its original placement and its actual row.
#[derive(Clone)]
pub(crate) struct Target {
    pub backend: Entity<Backend>,
    pub placement: Placement,
    pub link: LibraryId,
    pub input: Input,
}

impl Target {
    /// A selectable card takes focus on a mouse press and converts any Space release to
    /// a click. Keep this trading surface's keyboard and pointer gestures independent.
    pub(crate) fn bind(
        self,
        face: Stateful<Div>,
        painted: Option<Activation>,
        accent: u32,
    ) -> Stateful<Div> {
        let input = self.input.clone();
        let link = self.link;
        let key = self.clone();
        let down = painted.clone();
        face.when_some(painted.clone(), |face, keyboard| {
            face.track_focus(&input.focus)
                .focus_visible(move |s| s.border_2().border_color(rgb(accent)))
                .cursor_pointer()
                .on_key_down(move |event, window, cx| {
                    if key.input.focus.is_focused(window)
                        && !event.keystroke.modifiers.modified()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        cx.stop_propagation();
                        window.prevent_default();
                        if !event.is_held {
                            key.activate(&keyboard, window, cx);
                        }
                    }
                })
        })
        // A disabled face can finish a previous press but never start a new one.
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            if let Some(down) = &down {
                window.prevent_default();
                window.focus(&input.panel_focus, cx);
                input.down.set(Some((link, down.clone())));
            } else {
                input.cancel();
            }
        })
        .on_click(move |event, window, cx| {
            if let ClickEvent::Mouse(click) = event
                && let Some((link, original)) = self.input.down.take()
                && click.up.button == MouseButton::Left
            {
                if self.link == link && painted.as_ref() == Some(&original) {
                    self.activate(&original, window, cx);
                } else {
                    original.refused(painted.as_ref(), None, cx);
                }
            }
        })
    }

    /// A removal or a same-named replacement between draw and click cannot inherit a command.
    fn activate(&self, painted: &Activation, window: &mut Window, cx: &mut App) {
        let b = self.backend.read(cx);
        let current = match &self.placement {
            Placement::Panel { block, panel }
                if !block.is_preview() && slots::visible(*panel, cx) =>
            {
                b.block(&block.group, &block.name)
                    .and_then(|entry| entry.library_id())
            }
            Placement::Panel { .. } => None,
            Placement::Row { group, row, place } => b.bars(group).link(row, place),
        };
        if current == Some(self.link)
            && let Some(OwnBlock::Button(current)) = b.presets.library.get(self.link)
        {
            let current = current.clone();
            own_button::run(&current, painted.clone(), &self.backend, window, cx);
        } else {
            painted.refused(None, None, cx);
            window.refresh();
        }
    }
}

/// Localized icon choices appear both in the inspector and in twin tab labels.
pub(crate) fn icon_choices() -> [(Option<ButtonIcon>, std::borrow::Cow<'static, str>); 12] {
    use ButtonIcon as I;
    [
        (None, t!("editor.no_icon")),
        (Some(I::ArrowUp), t!("editor.arrow_up")),
        (Some(I::ArrowDown), t!("editor.arrow_down")),
        (Some(I::Close), t!("dialogs.close")),
        (Some(I::Copy), t!("report.selection.copy")),
        (Some(I::Replace), t!("telegram.server.token_replace")),
        (Some(I::Play), t!("local_core.start")),
        (Some(I::Pause), t!("toolbar.pause")),
        (Some(I::Bell), t!("editor.bell")),
        (Some(I::Star), t!("editor.star")),
        (Some(I::ChartPie), t!("editor.pie")),
        (Some(I::TrendingUp), t!("editor.trend")),
    ]
}

/// Localized color choices appear both in the inspector and in twin tab labels.
pub(crate) fn color_choices() -> [(ButtonColor, std::borrow::Cow<'static, str>); 5] {
    use ButtonColor as C;
    [
        (C::Neutral, t!("editor.neutral")),
        (C::Red, t!("editor.red")),
        (C::Green, t!("editor.green")),
        (C::Blue, t!("editor.blue")),
        (C::Amber, t!("editor.amber")),
    ]
}

/// Imported definitions cannot name arbitrary assets.
pub(crate) fn icon(value: ButtonIcon) -> &'static str {
    match value {
        ButtonIcon::ArrowUp => "icons/arrow-up.svg",
        ButtonIcon::ArrowDown => "icons/arrow-down.svg",
        ButtonIcon::Close => "icons/close.svg",
        ButtonIcon::Copy => "icons/copy.svg",
        ButtonIcon::Replace => "icons/replace.svg",
        ButtonIcon::Play => "icons/play.svg",
        ButtonIcon::Pause => "icons/pause.svg",
        ButtonIcon::Bell => "icons/bell.svg",
        ButtonIcon::Star => "icons/star.svg",
        ButtonIcon::ChartPie => "icons/chart-pie.svg",
        ButtonIcon::TrendingUp => "icons/trending-up.svg",
    }
}

/// Use the same theme roles on the swatches and on the actual face.
pub(crate) fn tone(value: ButtonColor) -> MoonTone {
    match value {
        ButtonColor::Neutral => MoonTone::Default,
        ButtonColor::Blue => MoonTone::Info,
        ButtonColor::Green => MoonTone::Positive,
        ButtonColor::Red => MoonTone::Danger,
        ButtonColor::Amber => MoonTone::Warning,
    }
}

/// The command never shares the caption's ellipsis. Only shrink the type when even
/// the command alone is wider than the entire available line.
pub(crate) fn command_line(text: String, size: Pixels, measured: f32, room: f32) -> Div {
    div()
        .flex_none()
        .whitespace_nowrap()
        .text_size(size * (room.max(1.) / measured.max(1.)).min(1.))
        .debug_selector(|| "own-command".into())
        .child(text)
}

/// Stack a disclosed trade below the caption. Drop the recipient before the trade,
/// then the caption itself when the block has only one line.
fn body(
    button: &Button,
    state: &ButtonState,
    color: u32,
    slot: Size<Pixels>,
    cx: &App,
) -> impl IntoElement {
    let width = (slot.width.as_f32() - 12.).max(0.);
    let short = state.command.is_some() && slot.height < px(34.);
    let caption = design::ui_text_width_zoomed(cx, &state.caption, 13., 600., false).ceil();
    let measure = |s: &str| design::mono_caption_text_width(cx, s, 500.).ceil();
    let mut detail = state.reach.clone();
    if let Some(command) = &state.command {
        detail = if !short && !state.reach.is_empty() {
            format!("{command} · {}", state.reach)
        } else {
            command.clone()
        };
        if measure(&detail) > width {
            detail.clone_from(command);
        }
    }
    let target = measure(&detail);
    let inline = if detail.is_empty() {
        caption
    } else {
        caption + 22. + target
    };
    let stack = !detail.is_empty()
        && slot.height >= px(34.)
        && (state.command.is_some() || slot.width <= px(230.) || inline > width);
    let needed = if stack { caption.max(target) } else { inline };
    let icon = button
        .icon
        .filter(|_| button.action.is_some() && needed + 21. <= width);
    let label = if stack { v_flex() } else { h_flex() }
        .min_w_0()
        .max_w_full()
        .items_center()
        .justify_center()
        .when(!short, |d| {
            d.child(covers::covered_if(
                button.label.is_some(),
                div()
                    .min_w_0()
                    .max_w_full()
                    .text_size(design::t_body_step_px(cx, -1.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .debug_selector(|| "own-button-caption".into())
                    .child(state.caption.clone()),
            ))
        })
        .when(state.command.is_some(), |d| {
            d.child(covers::covered_whole(
                command_line(detail, design::t_caption(cx), target, width)
                    .font_family(design::mono())
                    .line_height(px(14.))
                    .font_weight(FontWeight::MEDIUM),
            ))
        })
        .when(state.command.is_none() && !state.reach.is_empty(), |d| {
            d.child(covers::covered_whole(
                design::core_name()
                    .max_w_full()
                    .flex_none()
                    .text_size(design::t_caption(cx))
                    .line_height(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .debug_selector(|| "own-button-reach".into())
                    .child(if stack {
                        state.reach.clone()
                    } else {
                        format!(" · {}", state.reach)
                    }),
            ))
        });
    h_flex()
        .absolute()
        .inset_0()
        .px(px(4.))
        .gap(px(6.))
        .items_center()
        .justify_center()
        .overflow_hidden()
        .font_family(design::ui_font())
        .text_color(rgb(color))
        .when_some(icon, |d, i| {
            d.child(
                svg()
                    .path(self::icon(i))
                    .size(px(15.))
                    .flex_none()
                    .text_color(rgb(color)),
            )
        })
        .child(label)
}

/// Only an immutable painted activation plus a live target accepts input.
pub(crate) fn face(
    id: SharedString,
    button: &Button,
    state: ButtonState,
    target: Option<Target>,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let button = button.clone();
    super::common::fitted_content(move |slot, cx| draw(id, &button, state, target, slot, p, cx))
}

/// Do not leave a trading action enabled in a temporarily collapsed slot. At the
/// supported minimum both the caption and target have their full line height.
fn draw(
    id: SharedString,
    button: &Button,
    state: ButtonState,
    target: Option<Target>,
    slot: Size<Pixels>,
    p: MoonPalette,
    cx: &App,
) -> AnyElement {
    #[cfg(test)]
    super::instance::own::OwnPanel::record_face(&id, p, cx);
    let minimum = moon_core::config::presets::allocate::need(
        moon_core::config::presets::ids::BlockKind::Button,
    )
    .min;
    let fits = slot.width >= px(minimum[0] - 4.) && slot.height >= px(minimum[1] - 2.);
    let role = tone(button.color);
    let empty = button.action.is_none();
    let editing =
        target.is_none() && state.reason.as_deref() == Some(t!("own_button.editing").as_ref());
    let muted = !fits || !state.enabled() && !editing;
    let ink = if muted { p.text_muted } else { role.color(p) };
    let edge = if muted || button.color == ButtonColor::Neutral {
        p.border
    } else {
        ink
    };
    let root = div()
        .id(id.clone())
        .relative()
        .size_full()
        .overflow_hidden()
        .border_1()
        .border_color(rgb(edge))
        .bg(rgb(p.panel_high))
        .rounded(px(6.))
        .debug_selector(|| "own-button-face".into());
    let content = body(button, &state, ink, slot, cx);
    let root = if empty {
        root.border_dashed()
            .debug_selector(|| "own-button-empty".into())
    } else {
        root.when(!muted && button.color != ButtonColor::Neutral, |d| {
            d.bg(design::moon_alpha(ink, 0.07))
        })
        .when(state.pressed, |d| {
            d.border_2()
                .bg(design::moon_alpha(ink, 0.15))
                .debug_selector(|| "own-button-pressed".into())
        })
        .when(muted, |d| d.debug_selector(|| "own-button-disabled".into()))
    }
    .child(content);
    let mut text = state.tooltip;
    if !fits && state.activation.is_some() {
        text.push_str(". ");
        text.push_str(&t!("own_button.too_small"));
    }
    let root = root.when_some(target, |root, target| {
        let painted = state.activation.filter(|_| fits);
        let root = root.when(painted.is_some(), |root| {
            let hover = if button.color == ButtonColor::Neutral {
                p.border_hover
            } else {
                ink
            };
            root.hover(move |s| s.border_color(rgb(hover)).bg(design::moon_alpha(ink, 0.19)))
        });
        target.bind(root, painted, p.accent)
    });
    LiveTip { id, text, root }.into_any_element()
}

/// Library cards are inert drag sources and can grow vertically to show the full command.
pub(crate) fn card(
    button: &Button,
    state: &ButtonState,
    width: f32,
    index: usize,
    cx: &App,
) -> AnyElement {
    let p = MoonPalette::active(cx);
    let muted =
        !state.enabled() && state.reason.as_deref() != Some(t!("own_button.editing").as_ref());
    let ink = if muted {
        p.text_muted
    } else {
        tone(button.color).color(p)
    };
    let edge = if muted || button.color == ButtonColor::Neutral {
        p.border_hover
    } else {
        ink
    };
    let label = super::instance::own::caption::Caption {
        id: format!("own-button-lines-{index}").into(),
        text: state.text(),
        width: width - 16.,
        ink,
    };
    v_flex()
        .w_full()
        .min_h(px(64.))
        .pt(px(26.))
        .pb(px(6.))
        .px(px(5.))
        .rounded(px(6.))
        .justify_center()
        .items_center()
        .border_1()
        .border_color(rgb(edge))
        .when(!muted && button.color != ButtonColor::Neutral, |d| {
            d.bg(design::moon_alpha(ink, 0.07))
        })
        .when(button.action.is_none(), |d| d.border_dashed())
        .when(state.pressed, |d| {
            d.border_2().bg(design::moon_alpha(ink, 0.13))
        })
        .when_some(button.icon, |d, i| {
            d.child(svg().path(icon(i)).size(px(14.)).text_color(rgb(ink)))
        })
        .child(covers::covered_if(
            button.label.is_some() || !state.reach.is_empty(),
            label,
        ))
        .into_any_element()
}
