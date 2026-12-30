//! Real pointer gestures on registered preset panels. A direct call to the command
//! route would miss stale handlers, covered tabs and faces that never repainted.

use std::sync::Arc;

use gpui::{Entity, Modifiers, Pixels, Point, VisualTestContext};
use moon_core::config::{
    KeySlot as K,
    presets::{
        PresetMode,
        library::{LibraryId, OwnBlock},
        sections::blocks::{BlockEntry, BlockSettings},
    },
};

use super::*;
use crate::panels::instance::{live, own::OwnPanel};

mod appearance;
mod commands;
mod lifecycle;
mod selection;
mod windows;

const BUTTON: &str = "own-block-Button";
const OTHER: &str = "ChartTabs~copy";
const B_MARKET: &str = "XBETAUSDT";

/// Use real library ids so changing an entry exercises the same lookup as a saved preset.
fn definition(action: ButtonAction) -> OwnBlock {
    OwnBlock::Button(Button {
        action: Some(action),
        ..Default::default()
    })
}

/// A placement keeps its identity while another window edits the linked command.
fn link(id: LibraryId) -> BlockEntry {
    BlockEntry {
        settings: Some(BlockSettings::Button { library: id }),
        ..Default::default()
    }
}

/// Put the button beside one or two real charts through the file-backed preset picker.
fn install(t: &mut Terminal, action: ButtonAction, pair: bool) -> LibraryId {
    let id = t.backend.update(&mut t.cx, |b, _| {
        Arc::make_mut(&mut b.presets.library)
            .add(definition(action))
            .unwrap()
    });
    let mode = PresetMode::Manual;
    let mut entries = copies::charts(mode);
    entries.entries.insert("Button".into(), link(id));
    let tree = if pair {
        copies::row(&["ChartTabs", OTHER, "Button"])
    } else {
        entries.entries.remove(OTHER);
        copies::row(&["ChartTabs", "Button"])
    };
    copies::choose(t, mode, &tree, entries);
    take_sent_core_commands();
    id
}

/// Address the actual panel through the dock, without reconstructing the button state.
fn panel(t: &Terminal, name: &str) -> Entity<OwnPanel> {
    t.shell.read_with(&t.cx, |shell, cx| {
        live::view(shell.dock.entity_id(), name, cx)
            .and_then(|view| view.downcast::<OwnPanel>().ok())
            .unwrap_or_else(|| panic!("missing panel {name}"))
    })
}

/// Compare what the panel last supplied to MoonUI, even if the source has since changed.
fn shown(t: &Terminal, name: &str) -> ButtonState {
    panel(t, name).read_with(&t.cx, |panel, _| panel.painted_button().clone())
}

/// Install another definition on the same live entity and deliver its ordinary redraw.
fn assign(t: &mut Terminal, id: LibraryId, action: ButtonAction) -> ButtonState {
    t.backend.update(&mut t.cx, |b, cx| {
        Arc::make_mut(&mut b.presets.library)
            .change(id, definition(action))
            .unwrap();
        cx.notify();
    });
    t.settle();
    let state = shown(t, "Button");
    assert!(state.enabled(), "{action:?}: {state:?}");
    state
}

/// Measure the live placement in content pixels and aim at its native card.
fn aim(t: &Terminal, selector: &'static str) -> (VisualTestContext, Point<Pixels>) {
    let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
    let bounds = v
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    assert!(!bounds.is_empty());
    let zoom = v.update(|w, _| w.content_zoom());
    let at = bounds.center().map(|x| x * zoom);
    v.simulate_mouse_move(at, None, Modifiers::none());
    (v, at)
}

/// Isolate the pointer sequence from any chart subscriptions sent during setup.
fn tap(t: &Terminal, selector: &'static str) {
    let (mut v, at) = aim(t, selector);
    take_sent_core_commands();
    v.simulate_click(at, Modifiers::none());
}
