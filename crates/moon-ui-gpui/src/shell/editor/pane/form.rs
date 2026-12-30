//! Block inspector. The form never owns a second copy of the preset.

use std::rc::Rc;

use gpui::{prelude::FluentBuilder, *};
use moon_core::config::presets::{
    edit::EditOp,
    ids::{BlockKind, kind_of},
    sections::blocks::{BlockEntry, BlockSettings},
};
use moon_ui::{
    MoonButton, MoonButtonIconSlot, MoonDisclosureDirection, MoonInput, MoonInputEvent,
    MoonInputState, MoonListItem, MoonPalette, MoonSegmentDensity, MoonSegmentItem,
    MoonSegmentedControl, MoonToggle, h_flex, v_flex,
};
use rust_i18n::t;

use super::{Screen, books, chart, header_default, tables};
use crate::{
    design,
    panels::common::text_tooltip,
    problem_report::covers::{self, Kind},
    shell::editor::{Editor, scene},
};

/// Apply the same protection to the current value and its expanded option.
pub(super) fn covered(kind: Option<Kind>, child: impl IntoElement) -> AnyElement {
    match kind {
        Some(kind) => covers::covered(kind, child),
        None => child.into_any_element(),
    }
}

/// Keep a common way back from either type of inspector.
pub(super) fn back_button(screen: &Entity<Screen>, compact: bool, cx: &App) -> Div {
    let back = screen.read(cx).editor.clone();
    let button = MoonButton::new("editor-back")
        .small()
        .ghost()
        .icon("icons/chevron-left.svg")
        .disabled(back.read(cx).saving)
        .on_click(move |_, w, cx| {
            w.blur();
            back.update(cx, |e, cx| e.select(None, cx));
        });
    let label = t!("editor.back").to_string();
    // A block container stretches the Ghost button and centres its content across the pane.
    h_flex()
        .flex_none()
        .mb(design::ui_px(cx, if compact { 0. } else { 6. }))
        .child(
            div()
                .flex_none()
                .debug_selector(|| "editor-back".into())
                .child(if compact {
                    button.tooltip(label)
                } else {
                    button.padding_x(4.).label(label)
                }),
        )
}

/// Give expanded options one text edge and a full-width click target. The outer tab stop
/// routes keyboard activation through the same click. MoonUI paints hover and selection.
pub(super) fn choice_row(
    id: (&'static str, usize),
    label: String,
    selected: bool,
    disabled: bool,
    cx: &App,
    choose: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    choice_row_with_inset(id, label, selected, disabled, 8., cx, choose)
}

/// Keep the whole row clickable when a menu needs more room around the label.
pub(super) fn choice_row_with_inset(
    (id, index): (&'static str, usize),
    label: String,
    selected: bool,
    disabled: bool,
    inset: f32,
    cx: &App,
    choose: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let p = MoonPalette::active(cx);
    div()
        .id((id, index))
        .w_full()
        .h(design::ui_px(cx, 26.))
        .flex_none()
        .rounded(design::ui_px(cx, 4.))
        .tooltip(text_tooltip(label.clone()))
        .when(!disabled, |d| {
            d.tab_index(0)
                .cursor_pointer()
                .focus_visible(move |s| s.border_1().border_color(rgb(p.accent)))
                .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                .on_click(choose)
        })
        .child(
            MoonListItem::new("editor-choice")
                .size_full()
                .py_0()
                .px(design::ui_px(cx, inset))
                .rounded(design::ui_px(cx, 4.))
                .selected(selected)
                .disabled(disabled)
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(design::t_body_step_px(cx, -1.5))
                        .text_color(rgb(if disabled { p.text_muted } else { p.text }))
                        .debug_selector(move || format!("editor-option-{id}-{index}"))
                        .child(label),
                ),
        )
}

/// A render-time projection. Every callback resolves its block again before writing.
pub(super) struct Form<'a> {
    pub screen: &'a Entity<Screen>,
    pub editor: &'a Editor,
    pub name: &'a str,
    pub kind: BlockKind,
    pub cx: &'a App,
    pub p: MoonPalette,
    pub width: f32,
    rows: Vec<AnyElement>,
}

/// Arbitrary placement ids and dock names must not share an inspector callback address.
pub(super) const ROW_PREFIX: &str = "row:";

/// Ignore a queued input event if its block or row placement has meanwhile gone away.
pub(super) fn update(
    editor: &Entity<Editor>,
    name: &str,
    cx: &mut App,
    f: impl FnOnce(&mut Editor, &str, &mut Context<Editor>),
) {
    editor.update(cx, |e, cx| {
        let selected = match name.strip_prefix(ROW_PREFIX) {
            Some(id) => e
                .buttons
                .selected()
                .is_some_and(|place| place.as_str() == id),
            None => e.selected.as_deref() == Some(name),
        };
        if !e.saving && selected {
            f(e, name, cx);
        }
    });
}

impl Form<'_> {
    /// Return the entry of this instance, never the canonical block's settings.
    pub fn entry(&self) -> Option<&BlockEntry> {
        self.editor
            .record
            .draft
            .view()
            .blocks
            .entries
            .get(self.name)
    }

    /// Missing settings leave the panel's default intact until a control changes.
    pub fn settings(&self) -> Option<&BlockSettings> {
        self.entry()?.settings.as_ref()
    }

    /// Lists occupy both columns, directly beneath their heading.
    pub fn add(&mut self, element: impl IntoElement) {
        self.rows.push(element.into_any_element());
    }

    /// Short inspectors can place the same action beside their preview. Its
    /// keyboard target and translated name stay available in the icon-only form.
    pub fn back(&self, compact: bool) -> Div {
        back_button(self.screen, compact, self.cx)
    }

    /// A field keeps the larger share of a narrow pane.
    fn label_width(&self) -> f32 {
        (self.width * 0.4)
            .min(design::ui_value(self.cx, 124.))
            .floor()
    }

    /// Reserve the disclosure caret and expose the full field value in its tooltip.
    fn field_text(&self, label: &str) -> String {
        let available = self.width - self.label_width() - design::ui_value(self.cx, 44.);
        design::fit_text(label, available, |s| {
            design::ui_body_text_width(self.cx, s, 600.)
        })
        .0
    }

    /// Keep a strict 36-pixel pitch. The label can wrap once or reveal its full text on hover.
    pub fn row(&mut self, id: &'static str, word: String, field: impl IntoElement) {
        let caption = div()
            .id(SharedString::from(format!("editor-label-{id}")))
            .debug_selector(|| format!("editor-label-{id}"))
            .w(px(self.label_width()))
            .flex_none()
            .max_h(design::ui_px(self.cx, 32.))
            .overflow_hidden()
            .text_color(rgb(self.p.text_muted))
            .text_size(design::t_body_step_px(self.cx, -0.5))
            .line_height(design::ui_px(self.cx, 16.))
            .tooltip(text_tooltip(word.clone()))
            .child(word);
        self.add(
            h_flex()
                .flex_none()
                .h(design::ui_px(self.cx, 36.))
                .w_full()
                .gap(design::ui_px(self.cx, 10.))
                .items_center()
                .child(caption)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .h(design::ui_px(self.cx, 28.))
                        .items_center()
                        .overflow_hidden()
                        .debug_selector(|| format!("editor-field-{id}"))
                        .child(field),
                ),
        );
    }

    /// Place the switch at the start of the field column like the adjacent selectors.
    pub fn toggle(
        &mut self,
        id: &'static str,
        word: String,
        on: bool,
        change: impl Fn(&mut Editor, &str, bool, &mut Context<Editor>) + 'static,
    ) {
        let editor = self.screen.read(self.cx).editor.clone();
        let name = self.name.to_owned();
        self.row(
            id,
            word,
            MoonToggle::new(id)
                .checked(on)
                .disabled(self.editor.saving)
                .on_change(move |&value, w, cx| {
                    w.blur();
                    update(&editor, &name, cx, |e, n, cx| change(e, n, value, cx));
                }),
        );
    }

    /// Short choices fit a segment row. Places with longer words expand inside the safe pane,
    /// so a pick can never land on a trading control behind a floating menu.
    pub fn choice<T: Clone + PartialEq + 'static>(
        &mut self,
        id: &'static str,
        caption: String,
        current: T,
        options: Vec<(T, String)>,
        change: impl Fn(&mut Editor, &str, T, &mut Context<Editor>) + 'static,
    ) {
        self.choice_with_availability(
            id,
            caption,
            current,
            options
                .into_iter()
                .map(|(key, label)| (key, label, false))
                .collect(),
            |_| None,
            change,
        );
    }

    /// Keep unavailable values readable in the expanded list without allowing a stale selection.
    pub fn choice_with_availability<T: Clone + PartialEq + 'static>(
        &mut self,
        id: &'static str,
        caption: String,
        current: T,
        options: Vec<(T, String, bool)>,
        cover: impl Fn(&T) -> Option<Kind>,
        change: impl Fn(&mut Editor, &str, T, &mut Context<Editor>) + 'static,
    ) {
        let available = self.width - self.label_width() - design::ui_value(self.cx, 10.);
        let selected = options.iter().position(|(key, _, _)| *key == current);
        #[cfg(test)]
        super::super::tests::CHOICES.with_borrow_mut(|values| {
            values.insert(id, selected);
        });
        let disabled = self.editor.saving || options.len() < 2;
        let ui = self.screen.downgrade();
        let name = self.name.to_owned();
        let choose = move |value: T, w: &mut Window, cx: &mut App| {
            w.blur();
            let _ = ui.update(cx, |s, cx| {
                s.pane.dismiss();
                update(&s.editor, &name, cx, |e, n, cx| change(e, n, value, cx));
                cx.notify();
            });
        };
        if id != "dock-tab"
            && (2..=4).contains(&options.len())
            && selected.is_some()
            && !options.iter().any(|(_, _, taken)| *taken)
        {
            let items: Vec<_> = options
                .iter()
                .map(|(key, label, _)| {
                    MoonSegmentItem::new("", label.clone())
                        .density(MoonSegmentDensity::Compact)
                        .fit_width(self.cx, 26., 4096.)
                        .selected(*key == current)
                        .disabled(disabled)
                })
                .collect();
            let needed = items.iter().map(|it| it.resolved_width()).sum::<f32>()
                + design::ui_value(self.cx, 8.);
            if needed <= available {
                self.row(
                    id,
                    caption,
                    // MoonUI paints the segments as a single control.
                    covers::covered_if(
                        options.iter().any(|(key, _, _)| cover(key).is_some()),
                        MoonSegmentedControl::new(id)
                            .density(MoonSegmentDensity::Compact)
                            .items(items)
                            .on_click(move |i, _, w, cx| {
                                if let Some((value, _, _)) = options.get(i) {
                                    choose(value.clone(), w, cx);
                                }
                            }),
                    ),
                );
                return;
            }
        }
        let label = selected
            .and_then(|i| options.get(i))
            .map(|(_, s, _)| s.clone())
            .unwrap_or_else(|| "—".into());
        let open = self.disclosure(id, caption, label, cover(&current), disabled);
        if open {
            let choose = Rc::new(choose);
            for (i, (value, label, taken)) in options.into_iter().enumerate() {
                let pick = choose.clone();
                self.add(
                    div()
                        .flex_none()
                        .w_full()
                        .h(design::ui_px(self.cx, 28.))
                        .debug_selector(|| format!("editor-{id}-{i}"))
                        .child(covered(
                            cover(&value),
                            choice_row(
                                (id, i),
                                label,
                                Some(i) == selected,
                                disabled || taken,
                                self.cx,
                                move |_, w, cx| pick(value.clone(), w, cx),
                            ),
                        )),
                );
            }
        }
    }

    /// Only one long list can be expanded inside the inspector.
    pub fn disclosure(
        &mut self,
        id: &'static str,
        caption: String,
        label: String,
        cover: Option<Kind>,
        disabled: bool,
    ) -> bool {
        let open = self.screen.read(self.cx).pane.expanded.as_deref() == Some(id);
        let weak = self.screen.downgrade();
        self.row(
            id,
            caption,
            covered(
                cover,
                MoonButton::new(id)
                    .small()
                    .full_width()
                    .padding_x(6.)
                    .label(self.field_text(&label))
                    .tooltip(label)
                    .disabled(disabled)
                    .trailing_icon(
                        MoonButtonIconSlot::caret(MoonDisclosureDirection::DownUp, open).size(8.),
                    )
                    .on_click(move |_, w, cx| {
                        w.blur();
                        let _ = weak.update(cx, |s, cx| {
                            s.pane.expanded = (!open).then(|| id.to_string());
                            if !open && id == "coin" {
                                s.pane
                                    .market
                                    .update(cx, |field, cx| field.sync_value(String::new(), cx));
                                s.pane.matches.refresh(s.editor.read(cx), "", cx);
                            }
                            cx.notify();
                        });
                    }),
            ),
        );
        open
    }

    /// Keep membership actions reachable when the toolbar cannot fit a single chart tab.
    pub fn chart_buttons(&mut self, close: Option<String>) {
        use moon_core::config::presets::sections::chart_tabs::TabKind;
        let mut actions = h_flex()
            .flex_none()
            .gap(design::ui_px(self.cx, 4.))
            .items_center();
        let button = |id: &'static str, text: String, action: chart::Action| {
            let editor = self.screen.read(self.cx).editor.clone();
            let name = self.name.to_owned();
            let closing = matches!(action, chart::Action::Close(_));
            let target = MoonButton::new(id)
                .xsmall()
                .ghost()
                .disabled(self.editor.saving)
                .on_click(move |_, w, cx| {
                    w.blur();
                    update(&editor, &name, cx, |e, n, cx| {
                        chart::edit(e, n, action.clone(), cx)
                    });
                });
            let target = if closing {
                target.icon("icons/close.svg").tooltip(text)
            } else {
                target.label(text)
            };
            div().debug_selector(move || id.into()).child(target)
        };
        actions = actions
            .child(button(
                "editor-fallback-add",
                t!("editor.add").to_string(),
                chart::Action::New(TabKind::Add),
            ))
            .child(button(
                "editor-fallback-set",
                t!("dock.twin.set").to_string(),
                chart::Action::New(TabKind::Custom),
            ));
        if let Some(id) = close {
            actions = actions.child(button(
                "editor-fallback-close",
                t!("editor.close_tab").to_string(),
                chart::Action::Close(id),
            ));
        }
        self.add(actions);
    }

    /// Instances inside a tab group keep their title preference when moved back out.
    pub fn header(&mut self) {
        let on = self
            .entry()
            .and_then(|e| e.header)
            .unwrap_or_else(|| header_default(self.name));
        self.toggle(
            "header",
            t!("editor.header").to_string(),
            on,
            |e, n, v, cx| e.configure(n, |b| b.header = Some(v), cx),
        );
    }
}

/// Give each instance its own input history and resync it after draft undo or redo.
fn panel_name(
    editor: &Entity<Editor>,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id = SharedString::from(format!("editor-panel-name-{name}"));
    let binding = window.use_keyed_state(id, cx, |window, cx| {
        // A propagated Enter may also arrive as text before the platform drops its input handler.
        let field = cx.new(|cx| {
            MoonInputState::new(window, cx).validate(|value, _| !value.contains(['\r', '\n']))
        });
        let editor = editor.downgrade();
        let name = name.to_owned();
        cx.subscribe_in(
            &field,
            window,
            move |_, field, event: &MoonInputEvent, window, cx| {
                let Some(editor) = editor.upgrade() else {
                    return;
                };
                match event {
                    MoonInputEvent::Change => {
                        let value = field.read(cx).value().to_string();
                        update(&editor, &name, cx, |e, name, cx| {
                            e.configure(
                                name,
                                |entry| entry.label = (!value.is_empty()).then_some(value),
                                cx,
                            );
                        });
                    }
                    MoonInputEvent::Focus | MoonInputEvent::Blur => {
                        editor.update(cx, |e, _| e.record.draft.finish_rename());
                    }
                    MoonInputEvent::PressEnter { .. } => window.blur(),
                }
            },
        )
        .detach();
        field
    });
    let field = binding.read(cx).clone();
    let editor = editor.read(cx);
    let saving = editor.saving;
    let value = editor
        .record
        .draft
        .view()
        .blocks
        .entries
        .get(name)
        .and_then(|entry| entry.label.as_deref())
        .unwrap_or_default();
    // Imported labels can contain line breaks. Display the same single line as the tab.
    let value = crate::display_text::flatten_lines(value);
    if field.read(cx).value().as_ref() != value {
        field.update(cx, |input, cx| input.set_value(value, window, cx));
    }
    covers::covered_input(
        &field,
        MoonInput::new("editor-panel-name")
            .state(&field)
            .size(design::INPUT_SIZE)
            .disabled(saving)
            .placeholder(t!("dock.tab.buttons").to_string()),
    )
}

/// Keep navigation and the two block actions equally available on every form.
pub(super) fn view(
    screen: &Entity<Screen>,
    name: &str,
    width: f32,
    p: MoonPalette,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let handle = screen.read(cx).editor.clone();
    let input =
        (kind_of(name) == Some(BlockKind::Buttons)).then(|| panel_name(&handle, name, window, cx));
    let editor = handle.read(cx);
    let row = name.starts_with(ROW_PREFIX);
    let Some(kind) = (if row {
        Some(BlockKind::Button)
    } else {
        kind_of(name)
    }) else {
        return v_flex();
    };
    let mut form = Form {
        screen,
        editor,
        name,
        kind,
        cx,
        p,
        width,
        rows: Vec::new(),
    };
    if !kind.is_own() {
        form.add(form.back(false));
        let title = scene::title(editor, name, &[], cx);
        form.add(
            div()
                .id("editor-heading")
                .flex_none()
                .w_full()
                .truncate()
                .mb(design::ui_px(cx, 12.))
                .text_size(design::t_body_step_px(cx, 1.))
                .font_weight(FontWeight::SEMIBOLD)
                .tooltip(text_tooltip(title.clone()))
                .child(title),
        );
    }
    if let Some(leaf) = screen
        .read(cx)
        .layout
        .leaves
        .iter()
        .find(|leaf| leaf.name == name && leaf.has_overflow())
    {
        let members = leaf
            .members
            .iter()
            .map(|member| {
                (
                    member.clone(),
                    scene::title(editor, member, &leaf.members, cx).to_string(),
                )
            })
            .collect();
        form.choice(
            "dock-tab",
            t!("dock.ctl.overflow").to_string(),
            name.to_owned(),
            members,
            |editor, _, name, cx| editor.select(Some(name), cx),
        );
    }
    match kind {
        BlockKind::Chart => chart::fields(&mut form),
        BlockKind::Books => books::fields(&mut form),
        BlockKind::BtcMini => tables::mini(&mut form),
        BlockKind::Button | BlockKind::Tile => super::own_form::fields(&mut form),
        BlockKind::Detects | BlockKind::DetectsStrip => tables::detects(&mut form),
        BlockKind::Buttons => {
            if let Some(input) = input {
                form.row("panel-name", t!("editor.panel_name").to_string(), input);
            }
            if let Some(members) = super::spare::members(screen, name, width, p, cx) {
                form.add(members);
            }
        }
        _ => tables::fields(&mut form),
    }
    let h = handle.clone();
    let remove = handle.clone();
    let duplicate_name = name.to_owned();
    let remove_name = name.to_owned();
    let copy = t!("editor.duplicate").to_string();
    let delete = t!("editor.remove").to_string();
    let split = design::ui_body_text_width(cx, &copy, 600.)
        + design::ui_body_text_width(cx, &delete, 600.)
        + design::ui_value(cx, 42.)
        > width;
    form.add(
        (if split { v_flex() } else { h_flex() })
            .flex_none()
            .w_full()
            .items_start()
            .gap(design::ui_px(cx, 4.))
            .mt(design::ui_px(cx, 12.))
            .pt(design::ui_px(cx, 12.))
            .border_t_1()
            .border_color(rgb(p.border_soft))
            .child(
                div().debug_selector(|| "editor-duplicate".into()).child(
                    MoonButton::new("editor-duplicate")
                        .small()
                        .ghost()
                        .label(copy)
                        .disabled(editor.saving)
                        .on_click(move |_, w, cx| {
                            w.blur();
                            update(&h, &duplicate_name, cx, |e, n, cx| {
                                if row {
                                    e.duplicate_row_button(cx);
                                } else {
                                    e.place(EditOp::Duplicate(n.into()), cx);
                                }
                            });
                        }),
                ),
            )
            .child(
                div().debug_selector(|| "editor-remove".into()).child(
                    MoonButton::new("editor-remove")
                        .small()
                        .ghost()
                        .text_segment(delete, p.red, 500.)
                        .disabled(editor.saving)
                        .on_click(move |_, w, cx| {
                            w.blur();
                            update(&remove, &remove_name, cx, |e, n, cx| {
                                if row {
                                    e.remove_button(cx);
                                } else {
                                    let _ = e.apply(EditOp::Remove(n.into()), cx);
                                }
                            });
                        }),
                ),
            ),
    );
    v_flex().flex_none().children(form.rows)
}
