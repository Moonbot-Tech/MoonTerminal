//! Drive the insertion surface without depending on the new definition or placement types.

use super::{Entry, act, cancel, open, run};
use gpui::{Modifiers, VisualTestContext};

/// An actual search, click and scene mount distinguish a working factory from a catalogue label.
#[test]
fn own_cards_create_their_real_panels() {
    run(
        concat!(module_path!(), "::own_cards_create_their_real_panels"),
        |t| {
            rust_i18n::set_locale("en");
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let click = |v: &mut VisualTestContext, id: &'static str| {
                let at = v
                    .debug_bounds(id)
                    .unwrap_or_else(|| panic!("missing {id}"))
                    .center();
                let zoom = v.update(|w, _| w.content_zoom());
                let point = at.map(|x| x * zoom);
                v.simulate_mouse_move(point, None, Modifiers::none());
                v.simulate_click(point, Modifiers::none());
                v.simulate_frame();
            };
            for (kind, id) in [
                ("Button", "editor-card-Button"),
                ("Tile", "editor-card-Tile"),
            ] {
                act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
                click(&mut v, "editor-search");
                v.simulate_input(kind);
                t.settle();
                click(&mut v, id);
                t.settle();
                assert!(crate::panels::registry::find(kind).is_some());
                act(t, |s, _, c| {
                    let editor = s.editing.as_ref().unwrap().read(c);
                    assert_eq!(editor.record.draft.view().dock.panel_names(), [kind]);
                    assert_eq!(editor.selected.as_deref(), Some(kind));
                });
                act(t, cancel);
            }
        },
    );
}
