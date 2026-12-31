//! Final-size drop targets, tab insertion and a clipped, unscaled block under the pointer.

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::presets::{
    allocate::need,
    edit::{EditOp, Side, Source, Target},
    ids::{BlockKind, kind_of},
};
use moon_ui::MoonPalette;
use rust_i18n::t;

use super::{
    Editor, Screen, Shell, dividers,
    drag::{BlockDrag, Proposal},
    empty,
    float::Projection,
    preview::Previews,
    scene::{at, bounds},
    strip,
};
use crate::{design, persistence::panel_meta};

/// A card does not yet have a mounted panel. Keep its temporary draft alive only during the drag.
pub(super) struct Carried {
    editor: Entity<Editor>,
    name: String,
    previews: Previews,
}

/// Build a card's actual panel once, without an edit event, journal entry or new live registration.
pub(super) fn prepare(
    screen: &Entity<Screen>,
    shell: &Shell,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    let state = screen.read(cx);
    let Some(BlockDrag { source, .. }) = state.block_drag() else {
        return;
    };
    let (kind, op) = match source {
        Source::New(kind) => (*kind, EditOp::Add(*kind)),
        Source::Library(kind, id) => (*kind, EditOp::Link(*kind, *id)),
        Source::Existing(_) | Source::Copy(_) => return,
    };
    if kind == BlockKind::Chart || state.carried.is_some() {
        return;
    }
    let e = state.editor.read(cx);
    #[cfg(test)]
    super::tests::CARRIED.with(|n| n.set(n.get() + 1));
    let mut record = e.record.clone();
    let mut area = e.area;
    let min = need(kind).min;
    area.size = [area.size[0].max(min[0]), area.size[1].max(min[1])];
    let landing = match record
        .draft
        .apply_in(&e.backend.read(cx).presets.library, op, area, |_| None)
    {
        Ok(landing) => landing,
        Err(why) => {
            screen.update(cx, |state, _| state.carried = Some(Err(why)));
            return;
        }
    };
    let model = Editor {
        dock: e.dock,
        backend: e.backend.clone(),
        group: e.group.clone(),
        window: e.window,
        mode: e.mode,
        name: e.name.clone(),
        record,
        area,
        selected: Some(landing.name.clone()),
        buttons: Default::default(),
        issue: None,
        scale: Default::default(),
        saving: false,
    };
    let charts = if kind == BlockKind::Books {
        state
            .previews
            .as_ref()
            .map(|p| p.neighbors(e.record.draft.focused_window()))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let editor = cx.new(|_| model);
    let mut previews = Previews::new(shell, cx);
    previews.sync_one(&editor, &landing.name, charts, window, cx);
    screen.update(cx, |state, _| {
        state.carried = Some(Ok(Carried {
            editor,
            name: landing.name,
            previews,
        }))
    });
}

/// A rejected split has no landing. Show which side failed without advertising an accepted size.
pub(super) fn refused(proposal: &Proposal) -> Bounds<Pixels> {
    let mut rect = proposal.fallback;
    if let EditOp::Place { target, .. }
    | EditOp::PlaceButton { target, .. }
    | EditOp::ButtonToBlock { target, .. } = &proposal.op
        && let Target::Window { side } | Target::Edge { side, .. } = target
    {
        match side {
            Side::Left | Side::Right => {
                rect.size.width *= 0.5;
                if *side == Side::Right {
                    rect.origin.x += rect.size.width;
                }
            }
            Side::Top | Side::Bottom => {
                rect.size.height *= 0.5;
                if *side == Side::Bottom {
                    rect.origin.y += rect.size.height;
                }
            }
        }
    }
    rect
}

/// Clip at the window, flip above the pointer at the bottom, and keep the label readable.
pub(super) fn flyer_rect(
    position: Point<Pixels>,
    desired: Size<Pixels>,
    viewport: Size<Pixels>,
    label: Option<Bounds<Pixels>>,
) -> Bounds<Pixels> {
    let width = desired.width.min((viewport.width - px(12.)).max(px(0.)));
    let height = desired.height.min((viewport.height - px(12.)).max(px(0.)));
    let below = position.y + px(14.);
    let above = position.y - px(14.) - height;
    let ys = if viewport.height - position.y >= px(180.) {
        [below, above]
    } else {
        [above, below]
    };
    let x = position.x;
    let left = x - px(12.) - width;
    let right = x + px(12.);
    let fit = |x: Pixels, y: Pixels| {
        let x = x.min(viewport.width - width - px(6.)).max(px(6.));
        let y = y.min(viewport.height - height - px(6.)).max(px(6.));
        Bounds::new(point(x, y), size(width, height))
    };
    let mut rect = fit(right, ys[0]);
    let Some(l) = label else { return rect };
    // A wide dimensions label can span both sides of the pointer. Try the short
    // step above or below it before moving the flyer past either end of the label.
    for y in [ys[0], ys[1], l.bottom() + px(9.), l.top() - height - px(9.)] {
        for x in [right, left] {
            let candidate = fit(x, y);
            if !l.intersects(&candidate) {
                return candidate;
            }
        }
    }
    for x in [l.right() + px(9.), l.left() - width - px(9.)] {
        let candidate = fit(x, ys[0]);
        if !l.intersects(&candidate) {
            return candidate;
        }
    }
    // A very short window can leave less than a full block either side of the label.
    let bottom = viewport.height - l.bottom() - px(15.);
    let top = l.top() - px(15.);
    rect.size.height = height.min(top.max(bottom).max(px(0.)));
    rect.origin.y = if top >= bottom {
        px(6.)
    } else {
        l.bottom() + px(9.)
    };
    rect
}

/// A tab gets a light wash with its label in the strip. A split nearly covers the old panel.
pub(super) fn target(
    state: &Screen,
    (surface, proposal): (Projection, &Proposal),
    name: &str,
    p: MoonPalette,
    viewport: Size<Pixels>,
    cx: &App,
) -> (Div, Option<Bounds<Pixels>>) {
    let row = matches!(proposal.op, EditOp::ButtonToRow { .. });
    if row
        && proposal.result.is_ok()
        && let Some(caret) = proposal.caret
    {
        return (
            div().absolute().inset_0().child(
                at(caret)
                    .debug_selector(|| "editor-button-caret".into())
                    .rounded(px(2.))
                    .bg(rgb(p.accent)),
            ),
            Some(caret),
        );
    }
    let remove = matches!(proposal.op, EditOp::Remove(_));
    let tab = matches!(
        proposal.op,
        EditOp::Place {
            target: Target::Tab { .. },
            ..
        } | EditOp::ButtonToBlock {
            target: Target::Tab { .. },
            ..
        } | EditOp::PlaceButton {
            target: Target::Tab { .. },
            ..
        }
    );
    let error = proposal.result.as_ref().err().copied();
    let mut rect = match &proposal.result {
        Ok(land) if !remove => surface.project(bounds(land.rect)),
        Ok(_) => proposal.fallback,
        Err(_) => refused(proposal),
    };
    if !row {
        rect.origin += state.bounds.origin;
    }
    let color = if error.is_some() { p.red } else { p.accent };
    let light = tab && error.is_none();
    let mark = at(rect)
        .debug_selector(|| "editor-highlight".into())
        .rounded(px(4.))
        .when(!light, |d| d.bg(design::moon_alpha(p.panel_high, 0.95)))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(4.))
                .border_2()
                .border_color(rgb(color))
                .when(error.is_some(), |d| {
                    d.border_dashed().debug_selector(|| "editor-no-room".into())
                })
                .bg(design::moon_alpha(
                    color,
                    if light { p.accent_tint_a } else { 0.20 },
                )),
        );
    let mut layer = div().absolute().inset_0().child(mark);
    if error.is_none()
        && let Some(mut caret) = proposal.caret
    {
        caret.origin += state.bounds.origin;
        return (
            layer.child(
                at(caret)
                    .debug_selector(|| "editor-caret".into())
                    .rounded(px(2.))
                    .bg(rgb(p.accent)),
            ),
            Some(caret),
        );
    }
    let (word, dimensions) = if let Some(why) = error {
        (
            proposal
                .refusal
                .map_or_else(|| strip::refusal(why), super::pane::windows::refusal),
            None,
        )
    } else if remove {
        (t!("editor.remove").to_string(), None)
    } else {
        (
            panel_meta::panel_title(name).to_string(),
            Some(format!(
                "{:.0} × {:.0}",
                rect.size.width.as_f32() / surface.scale,
                rect.size.height.as_f32() / surface.scale
            )),
        )
    };
    let gap = 8.;
    let extra = dimensions.as_ref().map_or(0., |s| {
        design::mono_body_text_width(cx, s, 400.).ceil() + gap
    });
    let width = px(design::ui_body_text_width(cx, &word, 600.).ceil() + extra + 26.)
        .min(viewport.width - px(12.));
    let height = px(if light { 22. } else { 30. });
    let x = if light {
        let end = state
            .layout
            .hit(proposal.fallback.center())
            .and_then(|leaf| leaf.tabs.last())
            .map_or(px(6.), |tab| {
                tab.rect.right() - proposal.fallback.left() + px(4.)
            });
        (rect.left() + end).min(rect.right() - width - px(6.))
    } else {
        rect.center().x - width * 0.5
    };
    let y = if light {
        rect.top() + px(6.)
    } else if rect.size.height < height + px(10.) {
        rect.top() - height - px(6.)
    } else {
        rect.center().y - height * 0.5
    };
    let label = Bounds::new(
        point(
            x.min(viewport.width - width - px(6.)).max(px(6.)),
            y.min(viewport.height - height - px(6.)).max(px(6.)),
        ),
        size(width, height),
    );
    layer = layer.child(
        at(label)
            .debug_selector(|| "editor-drop-label".into())
            .gap(px(gap))
            .rounded(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(design::t_body(cx))
            .font_weight(FontWeight::SEMIBOLD)
            .font_family(design::ui_font())
            .whitespace_nowrap()
            .bg(rgb(if error.is_some() {
                design::danger_color(p)
            } else {
                p.accent
            }))
            .text_color(rgb(if error.is_some() {
                p.panel_high
            } else {
                p.on_accent
            }))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .debug_selector(|| "editor-drop-title".into())
                    .child(word),
            )
            .when_some(dimensions, |row, size| {
                row.child(
                    div()
                        .flex_none()
                        .debug_selector(|| "editor-drop-dimensions".into())
                        .font_family(design::mono())
                        .font_weight(FontWeight::NORMAL)
                        .child(size),
                )
            }),
    );
    (layer, Some(label))
}

/// Keep one view per entity. The original slot draws a dimmed placeholder while its panel travels.
fn carried_view(state: &Screen, source: &Source) -> Option<AnyView> {
    match source {
        Source::New(_) | Source::Library(..) => {
            let item = state.carried.as_ref()?.as_ref().ok()?;
            item.previews.view(&item.name)
        }
        Source::Existing(name) | Source::Copy(name) => state.previews.as_ref()?.view(name),
    }
}

/// A new card can inherit a visible market. An existing tab must never borrow a neighbour's coin.
fn chart_caption(state: &Screen, source: &Source, cx: &App) -> String {
    let market = |name: &str| {
        let view = state
            .previews
            .as_ref()?
            .view(name)?
            .downcast::<crate::chart_tabs::ChartTabs>()
            .ok()?;
        view.read(cx).scene_market(cx).map(|(_, symbol)| symbol)
    };
    match source {
        Source::New(_) | Source::Library(..) => state
            .layout
            .leaves
            .iter()
            .filter(|leaf| kind_of(&leaf.name) == Some(BlockKind::Chart))
            .find_map(|leaf| market(&leaf.name)),
        Source::Copy(name) | Source::Existing(name) => market(name),
    }
    .unwrap_or_else(|| t!("dock.twin.stack_coin").to_string())
}

/// GPU charts draw under their own scissor. Only a card illustration travels with the pointer.
pub(super) fn paint(
    screen: &Entity<Screen>,
    p: MoonPalette,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let state = screen.read(cx);
    if let Some(super::drag::Gesture::Control(button)) = &state.gesture
        && button.motion.moving
    {
        return Some(button.paint(state, p, window, cx));
    }
    let Some(block) = state.block_drag() else {
        return dividers::readout(state, p, cx);
    };
    let name = match &block.source {
        Source::New(kind) | Source::Library(kind, _) => kind.panel_name(),
        Source::Existing(name) | Source::Copy(name) => name,
    };
    let viewport = window.viewport_size();
    let (layer, label) = block.target().map_or_else(
        || (div().absolute().inset_0(), None),
        |proposal| target(state, proposal, name, p, viewport, cx),
    );
    let rect = flyer_rect(
        block.position,
        size(px(240.), px(block.height)),
        viewport,
        label,
    );
    let mut content = div()
        .absolute()
        .left_0()
        .top_0()
        .w(rect.size.width)
        .h(px(block.height));
    content = if kind_of(name) == Some(BlockKind::Chart) {
        content.child(super::pane::chart_picture(
            chart_caption(state, &block.source, cx),
            p,
            cx,
        ))
    } else if let Some(view) = carried_view(state, &block.source) {
        content.child(view)
    } else {
        content.child(empty::placeholder(name, p, cx))
    };
    let mut flyer = at(rect)
        .id("editor-flyer-view")
        .debug_selector(|| "editor-flyer".into())
        .shadow_lg()
        .rounded(px(6.))
        .overflow_hidden()
        .bg(rgb(p.panel));
    if kind_of(name) == Some(BlockKind::Books)
        && let Some(book) = carried_view(state, &block.source)
            .and_then(|v| v.downcast::<crate::panels::ExchangeBooksPanel>().ok())
    {
        flyer = flyer.child(book.read(cx).scene_header(rect.size.width.as_f32(), cx));
        content = content.top(px(28.));
    } else if pane_header(state, &block.source, cx) {
        flyer = flyer.child(
            crate::panels::panel_band(cx)
                .debug_selector(|| "editor-flyer-header".into())
                .h(px(30.))
                .px(px(10.))
                .bg(rgb(p.shell_high))
                .font_family(design::ui_font())
                .text_size(design::t_caption(cx))
                .font_weight(FontWeight::SEMIBOLD)
                .child(panel_meta::panel_title(name)),
        );
        content = content.top(px(30.));
    }
    Some(
        layer
            .child(
                flyer.child(content).child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(CursorStyle::ClosedHand)
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(p.border)),
                ),
            )
            .into_any_element(),
    )
}

/// A carried block keeps its own header preference, including a bare slot's default.
fn pane_header(state: &Screen, source: &Source, cx: &App) -> bool {
    let (editor, name, bare) = match source {
        Source::New(kind) | Source::Library(kind, _) => match &state.carried {
            Some(Ok(item)) => (&item.editor, item.name.as_str(), false),
            _ => return super::pane::header_default(kind.panel_name()),
        },
        Source::Existing(name) | Source::Copy(name) => {
            let bare = state
                .layout
                .leaves
                .iter()
                .any(|leaf| leaf.name == *name && leaf.bare);
            (&state.editor, name.as_str(), bare)
        }
    };
    let choice = editor
        .read(cx)
        .record
        .draft
        .view()
        .blocks
        .entries
        .get(name)
        .and_then(|entry| entry.header);
    crate::panels::instance::editor_header(name, bare, choice)
}
