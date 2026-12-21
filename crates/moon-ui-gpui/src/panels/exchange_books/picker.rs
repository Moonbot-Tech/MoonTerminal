//! Keyboard navigation for the Root-owned fitted core menu.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::*;
use moon_core::session::CoreId;
use moon_ui::{MoonContextMenuWindowExt as _, MoonMenuItem, MoonWindowExt as _};

/// Reuse the same guarded selection for keyboard and mouse activation.
type Choose = dyn Fn(CoreId, &mut App);

/// A highlight is provisional. Only activation runs the panel's normal selection callback.
struct Picker {
    rows: Vec<(CoreId, String)>,
    selected: CoreId,
    index: Cell<usize>,
    position: Point<Pixels>,
    choose: Box<Choose>,
    keys: RefCell<Option<Subscription>>,
}

impl Picker {
    /// The overlay owns the only strong references. Replacement or dismissal drops the
    /// keystroke interceptor, including when a different menu replaces this one.
    fn show(self: &Rc<Self>, window: &mut Window, cx: &mut App) {
        let items = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, (core, name))| {
                let menu = self.clone();
                let core = *core;
                MoonMenuItem::with_key(format!("book-core-{core}"), name.clone())
                    .checked(core == self.selected)
                    .selected(i == self.index.get())
                    .on_click(move |_, window: &mut Window, cx: &mut App| {
                        window.close_context_menu(cx);
                        (menu.choose)(core, cx);
                    })
            })
            .collect();
        window.open_fitted_moon_context_menu(
            cx,
            "exchange-books-cores",
            self.position,
            items,
            super::view::COLUMN_W,
            360.,
        );
    }
}

/// Focus the selected core first. Tab and arrows cycle without applying intermediate choices.
pub(super) fn open(
    rows: Vec<(CoreId, String)>,
    selected: CoreId,
    position: Point<Pixels>,
    choose: impl Fn(CoreId, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(index) = rows.iter().position(|(id, _)| *id == selected) else {
        return;
    };
    let menu = Rc::new(Picker {
        rows,
        selected,
        index: Cell::new(index),
        position,
        choose: Box::new(choose),
        keys: RefCell::default(),
    });
    let weak = Rc::downgrade(&menu);
    let owner = window.window_handle();
    let keys = cx.intercept_keystrokes(move |ev, window, cx| {
        if owner != window.window_handle() {
            return;
        }
        let Some(menu) = weak.upgrade() else { return };
        let key = &ev.keystroke;
        let len = menu.rows.len();
        let i = menu.index.get();
        match key.key.as_str() {
            "up" | "down" | "tab" => {
                let backwards = key.key == "up" || (key.key == "tab" && key.modifiers.shift);
                menu.index
                    .set((i + if backwards { len - 1 } else { 1 }) % len);
                menu.show(window, cx);
            }
            "enter" | "space" => {
                window.close_context_menu(cx);
                (menu.choose)(menu.rows[i].0, cx);
            }
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    });
    menu.keys.replace(Some(keys));
    menu.show(window, cx);
}
