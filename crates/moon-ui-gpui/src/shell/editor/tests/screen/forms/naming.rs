//! The editor distinguishes proposing a new name, renaming and resolving a collision.

use super::*;
use crate::shell::editor::session::Entry;

/// Typing straight after either New command replaces the whole suggestion.
#[test]
fn both_new_preset_forms_select_the_proposed_name() {
    run(
        concat!(
            module_path!(),
            "::both_new_preset_forms_select_the_proposed_name"
        ),
        |t| {
            let mut v = view(t);
            for empty in [true, false] {
                let ed = open_entry(t, Entry::New { empty });
                let before = ed.read_with(&t.cx, |e, _| e.name.clone());
                assert!(!before.is_empty());
                v.simulate_input("New title");
                t.settle();
                assert_eq!(ed.read_with(&t.cx, |e, _| e.name.clone()), "New title");
                click(&mut v, "editor-cancel");
                t.settle();
            }
        },
    );
}

/// A collision is a suggestion, not permission to change the value before the first Done.
#[test]
fn taken_name_shows_a_live_suggestion_and_clears_on_the_next_edit() {
    run(
        concat!(
            module_path!(),
            "::taken_name_shows_a_live_suggestion_and_clears_on_the_next_edit"
        ),
        |t| {
            let ed = edit_pairs(t);
            let mut v = view(t);
            assert!(v.debug_bounds("editor-trouble").is_none());
            click(&mut v, "editor-name");
            v.simulate_keystrokes("ctrl-a");
            v.simulate_input("Scalping");
            t.settle();
            let notice = rect(&mut v, "editor-trouble");
            inside(notice, rect(&mut v, "editor-trouble-icon"));
            inside(notice, rect(&mut v, "editor-trouble-text"));
            ed.read_with(&t.cx, |e, _| {
                assert_eq!(e.name, "Scalping");
                assert!(e.issue.is_none());
            });
            v.simulate_input(" 3");
            t.settle();
            assert_eq!(ed.read_with(&t.cx, |e, _| e.name.clone()), "Scalping 3");
            assert!(v.debug_bounds("editor-trouble").is_none());
        },
    );
}

/// History steps and a save in progress have distinct Russian captions.
#[test]
fn russian_history_and_saving_use_the_editor_wording() {
    crate::test_locale::warm();
    let _ru = crate::test_locale::force("ru");
    assert_eq!(rust_i18n::t!("editor.undo").as_ref(), "Отменить шаг");
    assert_eq!(rust_i18n::t!("editor.redo").as_ref(), "Вернуть шаг");
    assert_eq!(rust_i18n::t!("editor.saving").as_ref(), "Сохраняю…");
}
