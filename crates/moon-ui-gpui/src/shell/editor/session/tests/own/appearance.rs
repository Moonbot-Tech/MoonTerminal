//! An own definition shares a command, while every placement inherits its host's appearance.

use super::super::{live, look::visible};
use super::*;
use crate::panels::instance::own::OwnPanel;
use gpui::VisualTestContext;
use moon_core::config::{
    UiThemeMode,
    presets::{sections::look::LookSection, user},
};
use moon_ui::MoonPalette;

/// Sample the palette inside the fitted face, including any inherited transform from the pane.
fn painted(t: &Terminal, preview: bool, mode: UiThemeMode, zoom: f32) {
    visible(t, t.window, mode, zoom);
    let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
    let _ = OwnPanel::take_face();
    let host_zoom = v.update(|w, c| {
        w.refresh();
        let _ = w.draw(c);
        w.content_zoom()
    });
    let container = if preview {
        "editor-preview-Button"
    } else {
        "own-block-Button"
    };
    let slot = v.debug_bounds(container).expect("placed button");
    assert!(!slot.is_empty());
    let (palette, scale) = OwnPanel::take_face().expect("button face repainted");
    assert_eq!(
        palette,
        if mode.is_light() {
            MoonPalette::LIGHT
        } else {
            MoonPalette::OBSIDIAN
        }
    );
    assert!(
        (scale * host_zoom - zoom).abs() < 0.001,
        "button {scale} at host zoom {host_zoom}"
    );
}

/// A new draft panel follows each theme and zoom edit while the live definition remains untouched.
#[test]
fn own_button_preview_follows_the_draft_through_undo_and_redo() {
    run(
        concat!(
            module_path!(),
            "::own_button_preview_follows_the_draft_through_undo_and_redo"
        ),
        |t| {
            let before = live(t);
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            edit(t, EditOp::Add(BlockKind::Button));
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, cx| {
                    let id = e.record.draft.view().blocks.entries["Button"]
                        .library_id()
                        .unwrap();
                    e.change_own(id, button("Preview"), cx);
                })
            });
            painted(t, true, UiThemeMode::Light, 1.);
            edit(
                t,
                EditOp::Look(LookSection::new(Some(UiThemeMode::Obsidian), Some(150))),
            );
            painted(t, true, UiThemeMode::Obsidian, 1.5);
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, cx| e.undo(cx))
            });
            painted(t, true, UiThemeMode::Light, 1.);
            act(t, |s, _, c| {
                s.editing.as_ref().unwrap().update(c, |e, cx| e.redo(cx))
            });
            painted(t, true, UiThemeMode::Obsidian, 1.5);
            act(t, cancel);
            assert_eq!(live(t), before);
        },
    );
}

/// A library deletion updates a sibling's dock without resetting its private appearance.
#[test]
fn deleting_a_shared_button_preserves_the_peer_look() {
    use super::super::{PEER, SIZE, peers::peer};
    run(
        concat!(
            module_path!(),
            "::deleting_a_shared_button_preserves_the_peer_look"
        ),
        |t| {
            let key = create(t, "First", None);
            let first = load(t).active(GROUP, PresetMode::Manual);
            create(t, "Second", Some(key));
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(
                t,
                EditOp::Look(LookSection::new(Some(UiThemeMode::Obsidian), Some(150))),
            );
            act(t, save);
            let second = load(t).active(GROUP, PresetMode::Manual);
            t.choose(&first);
            t.open_peer(PEER, SIZE);
            let handle = t.peer.as_ref().unwrap().1;
            peer(t, |s, w, c| {
                assert!(s.switch_preset(PresetMode::Manual, &second, w, c))
            });
            visible(t, handle, UiThemeMode::Obsidian, 1.5);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            act(t, |s, _, c| {
                s.editing
                    .as_ref()
                    .unwrap()
                    .update(c, |e, cx| e.delete_own(key, cx))
            });
            act(t, save);
            drain(t);
            peer(t, |s, _, c| {
                assert!(s.preset_pixels(c).0.panel_names().is_empty())
            });
            visible(t, handle, UiThemeMode::Obsidian, 1.5);
        },
    );
}

/// Persist the same library id under two definitions, then alternate between both actual docks.
#[test]
fn one_library_button_keeps_two_presets_looks_separate() {
    run(
        concat!(
            module_path!(),
            "::one_library_button_keeps_two_presets_looks_separate"
        ),
        |t| {
            let key = create(t, "First", None);
            let mode = PresetMode::Manual;
            let first = load(t).active(GROUP, mode);
            assert_eq!(create(t, "Second", Some(key)), key);
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            let dark = LookSection::new(Some(UiThemeMode::Obsidian), Some(150));
            edit(t, EditOp::Look(dark));
            act(t, save);
            let saved = load(t);
            let second = saved.active(GROUP, mode);
            assert_ne!(first, second);
            let library = Library::load(&paths::blocks_path());
            assert_eq!(library.entries().count(), 1);
            assert_eq!(library.get(key), Some(&button("Before")));
            for (id, expected) in [(&first, LookSection::default()), (&second, dark)] {
                let file = user::file(&paths::user_presets_dir(), id).unwrap();
                let wire: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
                assert_eq!(wire["format"], 7);
                let preset = saved.users.iter().find(|p| &p.id == id).unwrap();
                assert_eq!(LookSection::from_sections(mode, &preset.sections), expected);
            }
            painted(t, false, UiThemeMode::Obsidian, 1.5);
            for (id, mode, zoom) in [
                (&first, UiThemeMode::Light, 1.),
                (&second, UiThemeMode::Obsidian, 1.5),
            ] {
                t.choose(id);
                t.backend.read_with(&t.cx, |b, _| {
                    assert_eq!(b.block(GROUP, "Button").unwrap().library_id(), Some(key));
                    assert_eq!(b.presets.library.get(key), Some(&button("Before")));
                });
                painted(t, false, mode, zoom);
            }
        },
    );
}
