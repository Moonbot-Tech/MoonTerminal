//! Real picker actions and focus, with an isolated profile for each window.

use crate::shell::presets::tests::terminal::Terminal;
use crate::test_support::fixtures;
use moon_core::config::{
    WorkspaceMode,
    presets::{PresetMode, Sections, user},
};

use super::super::{Action, active_name};

mod guards;

const GROUP: &str = "UNIT_01";

/// A library import discloses only newly added trades, in picker order even after id remapping.
#[test]
fn staged_card_import_preserves_selection_and_explains_the_transfer() {
    use moon_core::config::presets::{
        Area, Draft, EditOp,
        ids::BlockKind,
        library::{Button, Library, OwnBlock},
    };
    run(
        concat!(
            module_path!(),
            "::staged_card_import_preserves_selection_and_explains_the_transfer"
        ),
        |t| {
            use moon_core::config::{KeySlot as K, presets::actions::ButtonAction};
            let mut source = Library::default();
            let foreign = source
                .add(OwnBlock::Button(Button {
                    label: Some("Cancel Buy".into()),
                    action: Some(ButtonAction::Key(K::PanicSell)),
                    ..Default::default()
                }))
                .unwrap();
            let mut preset = user::snapshot("Imported", PresetMode::Auto, Sections::new()).unwrap();
            let mut draft = Draft::open(
                preset.clone(),
                &[],
                37,
                Default::default(),
                Default::default(),
            )
            .unwrap();
            draft
                .apply_in(
                    &source,
                    EditOp::Link(BlockKind::Button, foreign),
                    Area {
                        size: [1094., 606.],
                        gap: 8.,
                    },
                    |_| None,
                )
                .unwrap();
            for (slot, label) in [
                (K::NewLong, "New Long"),
                (K::PanicSell, "Exit"),
                (K::ChartShot, "Image"),
            ] {
                let id = source
                    .add(OwnBlock::Button(Button {
                        label: Some(label.into()),
                        action: Some(ButtonAction::Key(slot)),
                        ..Default::default()
                    }))
                    .unwrap();
                draft
                    .apply_in(
                        &source,
                        EditOp::Link(BlockKind::Button, id),
                        Area {
                            size: [1094., 606.],
                            gap: 8.,
                        },
                        |_| None,
                    )
                    .unwrap();
            }
            draft.sections().merge_into(&mut preset.sections).unwrap();
            let path = moon_core::config::paths::user_presets_dir().join("share.json");
            user::export_with_library(&path, &preset, &source).unwrap();
            let (p, widened) = user::read_import(&path).unwrap();
            let before = t.act(|s, _, c| {
                let before = s.backend.read(c).presets.active(GROUP, PresetMode::Manual);
                s.register_import(p, widened, c);
                assert!(s.backend.read(c).presets.users.is_empty());
                before
            });
            t.backend
                .update(&mut t.cx, |b, _| b.finish_pending_persistence());
            t.settle();
            t.with_shell(|s, _, c| {
                let state = &s.backend.read(c).presets;
                assert_eq!(state.active(GROUP, PresetMode::Manual), before);
                assert!(s.preset_picker_open);
                assert_eq!(state.users.len(), 1);
                assert!(state.library.get(foreign).is_none());
                let local = state
                    .library
                    .entries()
                    .find(|e| e.block == *source.get(foreign).unwrap())
                    .unwrap();
                assert_eq!(state.library_uses(local.id, None), 1);
                assert_eq!(
                    *state.library,
                    Library::load(&moon_core::config::paths::blocks_path())
                );
                let text = s.picker.notices.info.as_deref().unwrap();
                assert!(
                    text.contains("AUTO")
                        && text.contains("Custom blocks · 4")
                        && !text.contains("Cancel Buy")
                        && text.ends_with("\nTrading buttons: Panic Sell, New Long"),
                    "{text}"
                );
            });
            let mut view = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            let summary = view.debug_bounds("preset-info").unwrap();
            let line = view.debug_bounds("preset-trading-commands").unwrap();
            assert!(line.top() > summary.top() && summary.intersect(&line) == line);
            t.act(|s, _, cx| {
                let list = "Cancel buys in all bots, New Long, Split Order X (7), ".repeat(6);
                s.inform(format!("Imported\nTrading buttons: {list}Panic Sell"), cx);
            });
            let full = view.debug_bounds("preset-info").unwrap();
            let wrapped = view.debug_bounds("preset-trading-commands").unwrap();
            assert!(wrapped.size.height > line.size.height * 2.);
            assert!(full.intersect(&wrapped) == wrapped && full.top() >= gpui::px(0.));
            let (again, widened) = user::read_import(&path).unwrap();
            t.act(|s, _, cx| s.register_import(again, widened, cx));
            t.backend
                .update(&mut t.cx, |b, _| b.finish_pending_persistence());
            t.settle();
            t.with_shell(|s, _, _| {
                let text = s.picker.notices.info.as_deref().unwrap();
                assert!(!text.contains("Trading buttons"), "{text}");
            });
        },
    );
}

/// A real window over synthetic markets, with an empty private catalogue.
fn run(test: &str, check: fn(&mut Terminal)) {
    run_with_cores(test, 1, check);
}

/// The second group in the synthetic catalogue begins at the eleventh core.
fn run_with_cores(test: &str, cores: usize, check: fn(&mut Terminal)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _en = crate::test_locale::force("en");
            let mut cx = Terminal::app();
            let backend = cx.update(|app| fixtures::backend_with_cores(cores, app));
            backend.update(&mut cx, |b, _| {
                b.layout
                    .workspace_mode_by_group
                    .insert(GROUP.into(), WorkspaceMode::Classic);
                b.presets.group_mut(GROUP);
                b.presets_writable = true;
                b.persist_allowed = true;
            });
            let mut t = Terminal::open(cx, backend, GROUP, [1094., 606.], None);
            t.act(|shell, w, c| shell.set_preset_picker_open(true, w, c));
            check(&mut t);
        });
    });
}

/// The initial free name and a forced collision both require explicit user consent.
#[test]
fn session_regression_picker_requires_second_press_on_collision() {
    run(
        concat!(
            module_path!(),
            "::session_regression_picker_requires_second_press_on_collision"
        ),
        |t| {
            let name = t.with_shell(|s, _, cx| active_name(s.backend.read(cx), GROUP));
            t.act(|s, w, c| s.preset_action(Action::SaveAs, w, c));
            t.with_shell(|s, w, c| {
                let input = s.picker.editor.clone().expect("field");
                assert_eq!(input.read(c).value().to_string(), format!("{name} 2"));
                input.update(c, |field, c| field.set_value(name.clone(), w, c));
                s.preset_action(Action::Save, w, c);
                assert!(s.backend.read(c).presets.users.is_empty());
                assert_eq!(input.read(c).value().to_string(), format!("{name} 2"));
            });
            t.act(|s, w, c| s.preset_action(Action::Save, w, c));
            t.backend
                .update(&mut t.cx, |b, _| b.finish_pending_persistence());
            t.settle();
            t.with_shell(|s, _, c| {
                let b = s.backend.read(c);
                assert_eq!(b.presets.users.len(), 1);
                assert_eq!(active_name(b, GROUP), format!("{name} 2"));
            });
        },
    );
}

/// A hidden filter must not silently broaden the rows in a portable preset.
#[test]
fn imported_scope_notice_includes_only_affected_tables_and_skips() {
    run(
        concat!(
            module_path!(),
            "::imported_scope_notice_includes_only_affected_tables_and_skips"
        ),
        |t| {
            let fields = Sections::from([
                ("chart_tabs".into(), serde_json::json!(["main"])),
                (
                    "blocks".into(),
                    serde_json::json!({"entries": {
                        "Orders": {"settings":{"kind":"table","cores":{"uids":[99881]},"filter_row":false}},
                        "Report": {"settings":{"kind":"report","table":{"cores":{"uids":[99882]}}}},
                        "Assets": {"settings":{"kind":"table","cores":"all"}}
                    }}),
                ),
            ]);
            let name = "Long".repeat(16);
            let p = user::snapshot(&name, PresetMode::Manual, fields).expect("definition");
            let path = moon_core::config::paths::user_presets_dir().join("transfer.json");
            user::export(&path, &p).expect("temporary export");
            // A newer sender may know a tab that our own exporter would never put on the wire.
            let mut wire: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            wire["sections"]["chart_tabs"] = serde_json::json!(["main", "unavailable_view"]);
            std::fs::write(&path, wire.to_string()).unwrap();
            let (p, affected) = user::read_import(&path).expect("import");
            let needed = t.act(|s, _, c| {
                s.register_import(p, affected, c);
                let text = s.picker.notices.info.as_deref().expect("notice");
                for word in [
                    "MANUAL",
                    name.as_str(),
                    "unavailable_view",
                    "Orders",
                    "Report",
                    "all cores",
                ] {
                    assert!(text.contains(word), "{text}");
                }
                assert!(!text.contains("Assets") && !text.contains("9988"));
                assert!(text.find("all cores").unwrap() < text.find("unavailable_view").unwrap());
                assert!(s.preset_picker_open);
                let end = text.find("Report").unwrap() + "Report".len();
                crate::design::ui_body_text_width(c, &text[..end], 400.)
                    + crate::design::ui_value(c, 22.)
            });
            let mut view = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            let info = view
                .debug_bounds("preset-info")
                .expect("visible scope notice");
            assert!(
                info.size.width.as_f32() + 1. >= needed,
                "{info:?} for {needed}"
            );
        },
    );
}

/// Import preserves the list and the old selection, even with skipped names and a pending undo.
#[test]
fn session_regression_import_stays_open_and_reports_mode_and_skips() {
    run(
        concat!(
            module_path!(),
            "::session_regression_import_stays_open_and_reports_mode_and_skips"
        ),
        |t| {
            t.act(|s, w, c| {
                let b = s.backend.read(c);
                let original = b.presets.active(GROUP, PresetMode::Manual);
                s.preset_action(Action::SaveAs, w, c);
                let fields = Sections::from([(
                    "chart_tabs".into(),
                    serde_json::json!(["main", "unavailable_view"]),
                )]);
                let p = user::snapshot("One", PresetMode::Auto, fields).expect("definition");
                s.register_import(p, Vec::new(), c);
                assert!(s.preset_picker_open && s.picker.editor.is_none());
                let text = s.picker.notices.info.as_deref().expect("notice");
                assert!(
                    text.contains("AUTO")
                        && text.contains("unavailable_view")
                        && text.contains("One")
                );
                assert_eq!(
                    s.backend.read(c).presets.active(GROUP, PresetMode::Manual),
                    original
                );
            });
        },
    );
}

/// An already occupied slot keeps both histories until the original undo can succeed. An order
/// guard then prevents reopening the scene, without preventing the restored journal write.
#[test]
fn cancel_undo_keeps_its_slot_on_collision_and_saves_under_a_guard() {
    use crate::shell::editor::session::{self, Entry};
    use moon_core::config::presets::{EditOp, LoadResult, PresetState, ids::BlockKind};
    run(
        concat!(
            module_path!(),
            "::cancel_undo_keeps_its_slot_on_collision_and_saves_under_a_guard"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, mode));
            gpui::AnyWindowHandle::from(t.window)
                .update(&mut t.cx, |_, w, c| {
                    t.shell.update(c, |s, c| {
                        session::open(s, Entry::Current, w, c);
                        s.editing.as_ref().unwrap().clone().update(c, |e, c| {
                            e.apply(EditOp::Add(BlockKind::Figures), c).unwrap();
                        });
                        let mut other = s
                            .backend
                            .read(c)
                            .presets
                            .drafts
                            .get(&id, mode)
                            .unwrap()
                            .clone();
                        other.name = "Later".into();
                        session::cancel(s, w, c);
                        s.backend.update(c, |b, _| b.presets.drafts.put(other));
                        s.undo_picker(w, c);
                        assert!(s.picker.notices.undo.is_some());
                        assert_eq!(
                            s.backend
                                .read(c)
                                .presets
                                .drafts
                                .get(&id, mode)
                                .unwrap()
                                .name,
                            "Later"
                        );
                        let guard = s.backend.update(c, |b, _| {
                            b.presets.drafts.take(&id, mode).unwrap();
                            b.preset_guards.hold(Some(GROUP.into()))
                        });
                        s.undo_picker(w, c);
                        assert!(s.editing.is_none());
                        assert!(s.picker.notices.undo.is_none());
                        drop(guard);
                    })
                })
                .unwrap();
            t.settle();
            t.backend
                .update(&mut t.cx, |b, _| b.finish_pending_persistence());
            let LoadResult::Loaded(state) = PresetState::load() else {
                panic!("journal missing")
            };
            let restored = state.drafts.get(&id, mode).unwrap();
            assert_ne!(restored.name, "Later");
            assert!(restored.record.draft.can_undo());
        },
    );
}

/// A window that has left MANUAL cannot show the old scene, but Undo Cancel must still
/// durably restore its history for the next visit to MANUAL.
#[test]
fn recovery_restore_after_a_mode_flip_returns_the_cancelled_draft_to_disk() {
    use crate::shell::editor::session::{self, Entry};
    use moon_core::config::presets::{EditOp, LoadResult, PresetState, ids::BlockKind};
    run(
        concat!(
            module_path!(),
            "::recovery_restore_after_a_mode_flip_returns_the_cancelled_draft_to_disk"
        ),
        |t| {
            let id = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            gpui::AnyWindowHandle::from(t.window)
                .update(&mut t.cx, |_, w, c| {
                    t.shell.update(c, |s, c| {
                        session::open(s, Entry::Current, w, c);
                        s.editing
                            .as_ref()
                            .expect("entered")
                            .clone()
                            .update(c, |e, c| {
                                e.apply(EditOp::Add(BlockKind::Figures), c).expect("edit");
                            });
                        session::cancel(s, w, c);
                    })
                })
                .unwrap();
            t.settle();
            t.backend.update(&mut t.cx, |b, c| {
                b.finish_pending_persistence();
                assert!(b.set_workspace_mode(GROUP, WorkspaceMode::AutoTrading, c));
            });
            t.settle();
            t.act(|s, w, c| {
                assert_eq!(s.applied_workspace_mode, WorkspaceMode::AutoTrading);
                assert!(s.picker.notices.undo.is_some());
                s.undo_picker(w, c);
                assert!(s.editing.is_none());
            });
            t.backend
                .update(&mut t.cx, |b, _| b.finish_pending_persistence());
            let LoadResult::Loaded(reloaded) = PresetState::load() else {
                panic!("journal missing")
            };
            assert!(
                reloaded
                    .drafts
                    .get(&id, PresetMode::Manual)
                    .expect("restored")
                    .record
                    .draft
                    .can_undo()
            );
        },
    );
}

/// Two independent actions must be present in the picker at the resize floor.
#[test]
fn session_regression_active_row_offers_edit_and_new() {
    run(
        concat!(
            module_path!(),
            "::session_regression_active_row_offers_edit_and_new"
        ),
        |t| {
            let mut visual = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            visual.update(|w, c| {
                let _ = w.draw(c);
            });
            let edit = visual.debug_bounds("preset-edit").expect("editor entry");
            let new = visual.debug_bounds("preset-new").expect("new preset");
            assert!(edit.size.width > gpui::px(0.) && new.size.width > gpui::px(0.));
            assert!(edit.bottom() <= new.top() || new.bottom() <= edit.top());
            assert!(new.left() >= gpui::px(0.) && new.right() <= gpui::px(1094.));
            assert!(edit.left() >= gpui::px(0.) && edit.right() <= gpui::px(1094.));
            visual.simulate_click(new.center(), gpui::Modifiers::none());
            visual.run_until_parked();
            assert!(visual.debug_bounds(NEW_MENU).is_some());
        },
    );
}

const NEW_MENU: &str = "preset-new:menu";

/// Open the menu in a drawn window. Returns the bounds of the picker and of one menu row.
fn open_new_menu(
    visual: &mut gpui::VisualTestContext,
    row: &'static str,
) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
    visual.update(|w, c| {
        let _ = w.draw(c);
    });
    let new = visual.debug_bounds("preset-new").expect("new preset");
    visual.simulate_click(new.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    (
        visual
            .debug_bounds("preset-picker-body")
            .expect("open picker"),
        visual.debug_bounds(row).expect("menu row"),
    )
}

/// The menu hangs over the picker and past its right edge. As the Root's context menu it lay below
/// the picker, which took the press; with the picker closing on outside presses, one on the
/// overhanging part closed it before the pick landed.
#[test]
fn new_preset_menu_takes_presses_over_and_outside_the_picker() {
    run(
        concat!(
            module_path!(),
            "::new_preset_menu_takes_presses_over_and_outside_the_picker"
        ),
        |t| {
            for outside in [false, true] {
                t.act(|s, w, c| s.set_preset_picker_open(true, w, c));
                let mut visual = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
                let (picker, row) = open_new_menu(&mut visual, "preset-new:menu:item:1");
                assert!(
                    row.left() < picker.right() && row.right() > picker.right() + gpui::px(12.)
                );
                let x = if outside {
                    row.right() - gpui::px(3.)
                } else {
                    row.left() + gpui::px(3.)
                };
                let at = gpui::point(x, row.center().y);
                visual.simulate_click(at, gpui::Modifiers::none());
                visual.run_until_parked();
                t.act(|s, w, c| {
                    assert!(s.editing.is_some(), "outside the picker: {outside}");
                    assert!(!s.preset_picker_open && !s.new_preset_menu_open());
                    crate::shell::editor::session::cancel(s, w, c);
                });
            }
        },
    );
}

/// One press outside dismisses the menu alone, the next one the picker.
#[test]
fn a_press_outside_closes_the_new_preset_menu_before_the_picker() {
    run(
        concat!(
            module_path!(),
            "::a_press_outside_closes_the_new_preset_menu_before_the_picker"
        ),
        |t| {
            let mut visual = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            open_new_menu(&mut visual, "preset-new:menu:item:0");
            let far = gpui::point(gpui::px(1080.), gpui::px(590.));
            for open in [true, false] {
                visual.simulate_click(far, gpui::Modifiers::none());
                visual.run_until_parked();
                t.with_shell(|s, _, _| {
                    assert!(!s.new_preset_menu_open());
                    assert_eq!(s.preset_picker_open, open);
                });
            }
        },
    );
}

/// A pointer press on the active row must actually reach the session behind the fitted popup.
#[test]
fn clicking_edit_opens_the_current_preset_without_switching_it() {
    run(
        concat!(
            module_path!(),
            "::clicking_edit_opens_the_current_preset_without_switching_it"
        ),
        |t| {
            let original = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            let mut visual = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            visual.update(|w, c| {
                let _ = w.draw(c);
            });
            let button = visual.debug_bounds("preset-edit").expect("active row");
            visual.simulate_click(button.center(), gpui::Modifiers::none());
            visual.run_until_parked();
            t.with_shell(|s, _, c| {
                let editor = s.editing.as_ref().expect("entered editor").read(c);
                assert_eq!(editor.record.draft.preset().id, original);
                let state = &s.backend.read(c).presets;
                assert_eq!(state.active(GROUP, PresetMode::Manual), original);
                assert!(state.drafts.get(&original, PresetMode::Manual).is_some());
                assert!(!s.preset_picker_open);
            });
        },
    );
}

/// A long active name puts Edit, Reset, Delete and the New menu in the same catalogue.
struct ActiveRow(f32);

impl gpui::Render for ActiveRow {
    /// Use the same content width as the popup at the minimum window width.
    fn render(
        &mut self,
        w: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use crate::shell::lite_popup::picker::{Room, content_limit};
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
        let width = content_limit(1094. / self.0, cx);
        let row = super::super::Row {
            id: moon_core::config::presets::PresetId::user("sample"),
            name: "W".repeat(64),
            description: rust_i18n::t!("presets.own").to_string(),
            active: true,
            edited: true,
            own: true,
        };
        gpui::div()
            .w(gpui::px(width))
            .debug_selector(|| "preset-width".into())
            .child(super::super::catalogue(
                &[row],
                &super::super::Picker::default(),
                None,
                std::rc::Rc::new(|_, _, _| {}),
                Room::new(width, w),
                moon_ui::MoonPalette::active(cx),
                cx,
            ))
    }
}

/// Wide rows keep the actions under the description and reserve the right edge for deletion.
#[test]
fn active_picker_actions_start_at_the_description_column() {
    fixtures::on_visual_stack(|| {
        let _en = crate::test_locale::force("en");
        let mut cx = fixtures::visual_app();
        cx.update(moon_ui::init);
        let window = cx.add_window(|_, _| ActiveRow(1.));
        let mut v = gpui::VisualTestContext::from_window(window.into(), &cx);
        v.simulate_frame();
        let desc = v.debug_bounds("preset-description-0").unwrap();
        let edit = v.debug_bounds("preset-edit").unwrap();
        let reset = v.debug_bounds("preset-reset").unwrap();
        let delete = v.debug_bounds("preset-delete").unwrap();
        assert_eq!(edit.left(), desc.left());
        assert!(edit.top() >= desc.bottom());
        let edited = v.debug_bounds("preset-edited").expect("edited caption");
        assert!(edit.right() <= reset.left() && reset.right() <= edited.left());
        assert!(delete.left() >= desc.right() && delete.top() < edit.top());
    });
}

/// A suggested name is valid on the second press. Only a genuinely invalid field is red.
#[test]
fn suggested_picker_name_has_no_invalid_border() {
    run(
        concat!(
            module_path!(),
            "::suggested_picker_name_has_no_invalid_border"
        ),
        |t| {
            let mut v = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            t.act(|s, w, c| s.preset_action(Action::SaveAs, w, c));
            let mut submit = |name: &str| {
                t.act(|s, w, c| {
                    let input = s.picker.editor.clone().unwrap();
                    input.update(c, |field, c| field.set_value(name.to_owned(), w, c));
                    s.preset_action(Action::Save, w, c);
                })
            };
            submit("");
            v.debug_bounds("preset-invalid-name")
                .expect("invalid value");
            submit("Scalping");
            v.debug_bounds("preset-name-error").expect("collision");
            assert!(v.debug_bounds("preset-invalid-name").is_none());
            v.debug_bounds("preset-valid-name")
                .expect("valid suggestion");
        },
    );
}

/// Translated labels must not push an edit action outside its column or into a sibling hitbox.
#[gpui::test]
fn active_actions_fit_at_the_resize_floor_in_every_language(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(|app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(
                moon_core::config::UiThemeMode::Light,
                1.,
            ),
            app,
        )
    });
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        for zoom in [1., 2.] {
            let window = cx.add_window(move |_, _| ActiveRow(zoom));
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            visual.simulate_frame();
            visual.simulate_frame();
            let area = visual.debug_bounds("preset-width").expect("content");
            let actions = ["preset-edit", "preset-reset", "preset-delete", "preset-new"];
            for (index, id) in actions.iter().enumerate() {
                let hit = visual.debug_bounds(id).expect("action");
                assert!(
                    hit.size.width > gpui::px(0.)
                        && hit.left() >= area.left()
                        && hit.right() <= area.right(),
                    "{language:?} at {zoom}x {id} {hit:?} outside {area:?}"
                );
                for other in &actions[..index] {
                    let old = visual.debug_bounds(other).expect("sibling");
                    assert!(
                        hit.left() >= old.right()
                            || old.left() >= hit.right()
                            || hit.top() >= old.bottom()
                            || old.top() >= hit.bottom(),
                        "{language:?} at {zoom}x {id} overlaps {other}"
                    );
                }
            }
            visual.update(|w, _| w.remove_window());
        }
    }
}

/// A kept draft is offered over the workspace even when the picker is closed.
#[test]
fn refused_resume_explains_the_order_guard_next_to_the_retry_link() {
    use crate::shell::editor::{
        gate,
        session::{self, Entry},
    };
    run(
        concat!(
            module_path!(),
            "::refused_resume_explains_the_order_guard_next_to_the_retry_link"
        ),
        |t| {
            gpui::AnyWindowHandle::from(t.window)
                .update(&mut t.cx, |_, w, c| {
                    t.shell
                        .update(c, |s, c| session::open(s, Entry::Current, w, c))
                })
                .unwrap();
            t.settle();
            let hold = t.act(|s, w, c| {
                assert!(s.editing.take().is_some() && !s.preset_picker_open);
                gate::end(&s.backend, w, c);
                s.backend.update(c, |b, bc| {
                    b.presets.drafts.open.remove(GROUP);
                    bc.notify();
                    b.preset_guards.hold(Some(GROUP.into()))
                })
            });
            let mut v = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            let link = v.debug_bounds("preset-resume").expect("resume link");
            v.simulate_click(link.center(), gpui::Modifiers::none());
            t.settle();
            let info = v.debug_bounds("preset-info").expect("visible reason");
            let link = v.debug_bounds("preset-resume").expect("retry link");
            assert!(info.bottom() <= link.top());
            t.with_shell(|s, _, _| {
                assert!(!s.preset_picker_open && s.editing.is_none());
                assert!(
                    s.picker
                        .notices
                        .info
                        .as_ref()
                        .unwrap()
                        .contains(rust_i18n::t!("presets.finish_edit").as_ref())
                );
            });
            drop(hold);
            v.simulate_click(link.center(), gpui::Modifiers::none());
            t.settle();
            t.with_shell(|s, _, _| assert!(s.editing.is_some()));
        },
    );
}

/// A long personal catalogue has two viewports. An import must reveal its row without selecting it.
#[test]
fn picker_reveals_the_active_row_then_the_new_import() {
    use gpui::{Modifiers, VisualTestContext, px};
    run(
        concat!(
            module_path!(),
            "::picker_reveals_the_active_row_then_the_new_import"
        ),
        |t| {
            let mode = PresetMode::Manual;
            t.act(|s, w, c| s.set_preset_picker_open(false, w, c));
            let active = t.backend.update(&mut t.cx, |b, _| {
                for i in 0..24 {
                    let p = user::snapshot(&format!("Row {i:02}"), mode, Sections::new()).unwrap();
                    b.presets.users.push(p);
                }
                let id = b.presets.users.last().unwrap().id.clone();
                b.presets.group_mut(GROUP).active_manual = id.clone();
                id
            });
            t.act(|s, w, c| s.set_preset_picker_open(true, w, c));
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let shown = |v: &mut VisualTestContext, id: &'static str| {
                let list = v
                    .debug_bounds("preset-personal-list")
                    .expect("personal viewport");
                let item = v.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
                assert!(
                    item.top() >= list.top() - px(1.) && item.bottom() <= list.bottom() + px(1.),
                    "{id} {item:?} outside {list:?}"
                );
                assert!(
                    item.top() >= px(0.) && item.bottom() <= px(606.),
                    "{id} {item:?}"
                );
                item
            };
            shown(&mut v, "preset-edit");
            assert!(
                v.debug_bounds("preset-controls-heading").is_none(),
                "placement edits belong to the draft, never to the live preset list"
            );
            assert!(v.debug_bounds("lite-tour").is_some());
            let preset = user::snapshot("A new row", mode, Sections::new()).unwrap();
            t.act(|s, _, c| s.register_import(preset, Vec::new(), c));
            shown(&mut v, "preset-fresh");
            assert_eq!(
                t.backend
                    .read_with(&t.cx, |b, _| b.presets.active(GROUP, mode)),
                active
            );
            t.act(|s, w, c| s.set_preset_picker_open(false, w, c));
            t.act(|s, w, c| s.set_preset_picker_open(true, w, c));
            assert!(v.debug_bounds("preset-fresh").is_none());
            let edit = shown(&mut v, "preset-edit");
            v.simulate_click(edit.center(), Modifiers::none());
            t.settle();
            t.with_shell(|s, _, _| assert!(s.editing.is_some()));
        },
    );
}

/// The reveal can scroll two containers. The actual platform press must still reach the
/// active preset at its new position when the workspace has twice the application zoom.
#[test]
fn zoomed_picker_edits_the_revealed_personal_row() {
    use gpui::{Modifiers, VisualTestContext, px};
    use moon_ui::MoonPalette;

    run(
        concat!(
            module_path!(),
            "::zoomed_picker_edits_the_revealed_personal_row"
        ),
        |t| {
            let mode = PresetMode::Manual;
            t.act(|s, w, c| s.set_preset_picker_open(false, w, c));
            let active = t.backend.update(&mut t.cx, |b, _| {
                for i in 0..15 {
                    let row =
                        user::snapshot(&format!("Layout {i:02}"), mode, Sections::new()).unwrap();
                    b.presets.users.push(row);
                }
                let own = user::snapshot(
                    "Zoomed layout",
                    mode,
                    Sections::from([(
                        "look".into(),
                        serde_json::json!({"theme":"obsidian","scale":200}),
                    )]),
                )
                .unwrap();
                let id = own.id.clone();
                b.presets.users.push(own);
                id
            });
            t.choose(&active);
            t.act(|s, w, c| s.set_preset_picker_open(true, w, c));
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let (zoom, viewport) = v.update(|w, cx| {
                assert_eq!(MoonPalette::active(cx), MoonPalette::OBSIDIAN);
                (w.content_zoom(), w.viewport_size())
            });
            assert_eq!(zoom, 2.);
            let list = v
                .debug_bounds("preset-personal-list")
                .expect("personal catalogue");
            let edit = v.debug_bounds("preset-edit").expect("revealed edit button");
            assert!(edit.top() >= list.top() - px(1.) && edit.bottom() <= list.bottom() + px(1.));
            assert!(edit.top() >= px(0.) && edit.bottom() <= viewport.height);
            assert!(edit.left() >= px(0.) && edit.right() <= viewport.width);
            let press = edit.center().map(|x| x * zoom);
            v.simulate_mouse_move(press, None, Modifiers::none());
            v.simulate_click(press, Modifiers::none());
            t.settle();
            t.with_shell(|s, _, cx| {
                let editor = s.editing.as_ref().expect("entered the editor").read(cx);
                assert_eq!(editor.record.draft.preset().id, active);
                assert_eq!(editor.record.draft.look().scale(), Some(200));
                assert!(!s.preset_picker_open);
            });
        },
    );
}

/// A standing restriction blocks writes. Group and mode errors clear on a later valid gesture.
#[test]
fn picker_refusals_are_scoped_to_the_current_gesture() {
    use super::super::{PresetRefusal, Problem};
    run(
        concat!(
            module_path!(),
            "::picker_refusals_are_scoped_to_the_current_gesture"
        ),
        |t| {
            t.with_shell(|s, w, c| {
                s.backend.update(c, |b, _| b.presets_writable = false);
                s.preset_action(Action::Import, w, c);
                assert!(matches!(
                    s.picker.error,
                    Some(Problem::Unavailable(PresetRefusal::ReadOnly))
                ));
                let hold = s.backend.update(c, |b, _| {
                    b.presets_writable = true;
                    b.preset_guards.hold(Some(GROUP.into()))
                });
                s.preset_action(Action::SaveAs, w, c);
                assert!(s.picker.editor.is_none());
                assert!(matches!(
                    s.picker.error,
                    Some(Problem::Unavailable(PresetRefusal::OrderEdit))
                ));
                let p = user::snapshot("Later", PresetMode::Manual, Sections::new()).unwrap();
                s.register_import(p, Vec::new(), c);
                assert!(s.preset_picker_open && s.backend.read(c).presets.users.len() == 1);
                drop(hold);
                let group = s
                    .backend
                    .update(c, |b, _| b.presets.groups.remove(GROUP).unwrap());
                s.preset_action(Action::SaveAs, w, c);
                assert!(matches!(
                    s.picker.error,
                    Some(Problem::Unavailable(PresetRefusal::MissingGroup))
                ));
                s.backend.update(c, |b, _| {
                    b.presets.groups.insert(GROUP.into(), group);
                    b.layout
                        .workspace_mode_by_group
                        .insert(GROUP.into(), WorkspaceMode::AutoTrading);
                });
                s.preset_action(Action::SaveAs, w, c);
                assert!(matches!(
                    s.picker.error,
                    Some(Problem::Unavailable(PresetRefusal::ModeChanged))
                ));
                s.backend.update(c, |b, _| {
                    b.layout
                        .workspace_mode_by_group
                        .insert(GROUP.into(), WorkspaceMode::Classic);
                });
                s.preset_action(Action::SaveAs, w, c);
                assert!(s.picker.editor.is_some() && s.picker.error.is_none());
            });
        },
    );
}

/// A later import cannot erase or prolong the action tied to an earlier deletion.
#[test]
fn notices_expire_independently_and_restore_the_assigned_name() {
    run(
        concat!(
            module_path!(),
            "::notices_expire_independently_and_restore_the_assigned_name"
        ),
        |t| {
            let p = user::snapshot("One", PresetMode::Manual, Sections::new()).unwrap();
            let id = p.id.clone();
            t.act(|s, w, c| {
                s.register_import(p.clone(), Vec::new(), c);
                s.preset_action(Action::Delete(id.clone()), w, c);
                assert!(s.picker.notices.undo.is_some());
            });
            let mut visual = gpui::VisualTestContext::from_window(t.window.into(), &t.cx);
            visual.update(|w, c| {
                let _ = w.draw(c);
            });
            let info = visual.debug_bounds("preset-info").expect("information");
            let undo = visual.debug_bounds("preset-notice").expect("action");
            assert!(info.bottom() < undo.top() && undo.bottom() < gpui::px(606.));
            for bounds in [info, undo] {
                assert!(
                    bounds.left() >= gpui::px(0.)
                        && bounds.right() <= gpui::px(1094.)
                        && bounds.size.width > gpui::px(0.)
                );
            }
            t.cx.executor()
                .advance_clock(std::time::Duration::from_secs(3));
            t.act(|s, w, c| {
                s.set_preset_picker_open(true, w, c);
                s.register_import(p.clone(), Vec::new(), c);
                assert!(s.picker.notices.undo.is_some() && s.picker.notices.info.is_some());
            });
            t.cx.executor()
                .advance_clock(std::time::Duration::from_secs(6));
            t.settle();
            t.act(|s, w, c| {
                assert!(s.picker.notices.undo.is_none() && s.picker.notices.message.is_none());
                assert!(s.picker.notices.info.is_some());
                s.preset_action(Action::Delete(id), w, c);
                s.register_import(p, Vec::new(), c);
                s.undo_picker(w, c);
                assert_eq!(s.backend.read(c).presets.users.len(), 2);
                assert!(
                    s.picker
                        .notices
                        .info
                        .as_deref()
                        .is_some_and(|text| text.contains("One 2"))
                );
            });
        },
    );
}

/// Count the enabled children of the exported snapshot, without the terminal or off entries.
#[test]
fn export_success_counts_only_enabled_windows_and_cancellation_says_nothing() {
    use crate::shell::presets::tests::windows::{save, separate};
    run(
        concat!(
            module_path!(),
            "::export_success_counts_only_enabled_windows_and_cancellation_says_nothing"
        ),
        |t| {
            let mut off = separate(2, &["News"]);
            off.enabled = false;
            let id = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                Default::default(),
                Some(vec![separate(1, &["Report"]), off]),
            );
            t.choose(&id);
            t.act(|s, w, c| s.preset_action(Action::Export, w, c));
            t.cx.simulate_new_path_selection(|_| None);
            t.settle();
            t.with_shell(|s, _, _| assert!(s.picker.notices.info.is_none()));
            t.act(|s, w, c| s.preset_action(Action::Export, w, c));
            let path = moon_core::config::paths::user_presets_dir().join("desk.preset.json");
            t.cx.simulate_new_path_selection(|_| Some(path.clone()));
            t.settle();
            assert!(path.exists());
            t.with_shell(|s, _, _| {
                let text = s.picker.notices.info.as_deref().expect("export feedback");
                assert!(
                    text.contains("Desktop")
                        && text.contains("1 window")
                        && !text.contains("2 windows"),
                    "{text}"
                );
            });
        },
    );
}
