//! Live placement tests over a real GPUI dock, with synthetic servers and a private profile.

mod windows;

use super::*;
use gpui::{Modifiers, VisualTestContext};
use moon_core::config::{
    GroupConfig, LiteCfg,
    presets::{
        Area, Draft, Preset, Sections, library::Library, sections::lite::LiteSectionPayload, user,
    },
};
use moon_core::config::{
    KeySlot,
    presets::{
        actions::{ButtonAction, WindowAction},
        edit::{Source, Target},
        library::{Button, LibraryId, OwnBlock},
    },
};

/// Create a definition while keeping the dock placement unchanged.
fn configure(t: &mut Terminal, name: &str, action: ButtonAction) -> LibraryId {
    act(t, |s, _, cx| {
        s.editing.as_ref().unwrap().update(cx, |editor, cx| {
            let id = editor.record.draft.view().blocks.entries[name]
                .library_id()
                .unwrap();
            editor.change_own(
                id,
                OwnBlock::Button(Button {
                    action: Some(action),
                    ..Default::default()
                }),
                cx,
            );
            id
        })
    })
}

/// Verify exact membership rather than treating size and sell slots as prefixes.
fn slots(t: &Terminal) -> std::collections::HashSet<KeySlot> {
    t.backend.read_with(&t.cx, |b, _| {
        b.own_button_slots
            .for_group(GROUP, b.workspace_mode(GROUP))
            .cloned()
            .unwrap_or_default()
    })
}

/// Each destination includes B5 as its only extra size, with a different Lite control count.
fn b5_preset(library: &Library, key: LibraryId, mode: PresetMode, name: &str, sizes: u8) -> Preset {
    let mut preset = user::snapshot(name, mode, Sections::new()).unwrap();
    let mut draft = Draft::open(
        preset.clone(),
        &[],
        21,
        Default::default(),
        Default::default(),
    )
    .unwrap();
    draft
        .apply_in(
            library,
            EditOp::Link(BlockKind::Button, key),
            Area {
                size: SIZE,
                gap: 8.,
            },
            |_| None,
        )
        .unwrap();
    if mode == PresetMode::Manual {
        draft
            .apply_in(
                library,
                EditOp::Place {
                    source: Source::New(BlockKind::Log),
                    target: Target::Tab {
                        strip: "Button".into(),
                        index: 1,
                    },
                },
                Area {
                    size: SIZE,
                    gap: 8.,
                },
                |_| None,
            )
            .unwrap();
    }
    draft.sections().merge_into(&mut preset.sections).unwrap();
    preset.sections.insert(
        "lite".into(),
        json!(LiteSectionPayload {
            cfg: LiteCfg {
                on: true,
                size_buttons: sizes.into(),
                ..Default::default()
            },
            silence_hidden_hotkeys: true,
        }),
    );
    preset
}

/// Use the actual Lite limiter, rather than considering a published set sufficient evidence.
fn b5_selected(t: &mut Terminal) {
    assert_eq!(slots(t), [KeySlot::OrderSize(4)].into());
    t.backend.update(&mut t.cx, |b, _| {
        assert!(b.layout.lite_silences(GROUP));
        assert!(b.lite_cfg(GROUP).on && b.lite_cfg(GROUP).size_buttons < 5);
        b.bound_lite_selection();
        let group = b.config.groups.iter().find(|g| g.name == GROUP).unwrap();
        assert_eq!(group.trade.order_size_sel, 4);
    });
}

/// On a cold start no GPUI view is registered. On a mode change the prior mode cannot grant
/// a slot. In both cases the destination's selected button must be counted before clamping.
#[test]
fn b5_survives_restart_preset_and_mode_changes_before_lite_clamps() {
    run(
        concat!(
            module_path!(),
            "::b5_survives_restart_preset_and_mode_changes_before_lite_clamps"
        ),
        |t| {
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            edit(t, EditOp::Add(BlockKind::Button));
            let id = configure(t, "Button", ButtonAction::Key(KeySlot::OrderSize(4)));
            type_name(t, "Original B5");
            act(t, save);
            drain(t);
            let (first, next) = t.backend.update(&mut t.cx, |b, _| {
                let mut add = |mode, name, sizes| {
                    let preset = b5_preset(&b.presets.library, id, mode, name, sizes);
                    b.presets
                        .add_user(&paths::user_presets_dir(), preset, &[], false)
                        .unwrap()
                };
                let first = add(PresetMode::Manual, "Small", 2);
                let next = add(PresetMode::Manual, "Smaller", 1);
                let auto = add(PresetMode::Auto, "Overview", 2);
                b.presets.active_auto = auto;
                b.presets.pending_auto_apply = true;
                if !b.config.groups.iter().any(|g| g.name == GROUP) {
                    b.config.groups.push(GroupConfig::new(GROUP));
                }
                b.config
                    .groups
                    .iter_mut()
                    .find(|g| g.name == GROUP)
                    .unwrap()
                    .trade
                    .order_size_sel = 4;
                b.own_button_slots = Default::default();
                (first, next)
            });
            t.choose(&first);
            b5_selected(t);
            for name in ["Button", "Log"] {
                act(t, |s, w, c| {
                    s.dock.update(c, |dock, cx| {
                        assert!(dock.activate_panel_by_name(name, w, cx))
                    })
                });
                b5_selected(t);
            }
            drain(t);
            t.backend.update(&mut t.cx, |b, _| {
                assert!(b.presets.save());
                let loaded = crate::startup::boot::load_presets(
                    &[GROUP.to_owned()],
                    &mut b.layout,
                    &b.dock_states,
                    None,
                    &Default::default(),
                    &b.chart_specs,
                    &b.detached,
                    true,
                );
                assert!(loaded.writable);
                b.presets = loaded.state;
                b.own_button_slots = Default::default();
                crate::panels::instance::own::slots::seed(b);
            });
            b5_selected(t);
            t.choose(&next);
            b5_selected(t);
            for mode in [WorkspaceMode::AutoTrading, WorkspaceMode::Classic] {
                t.backend.update(&mut t.cx, |b, app| {
                    assert!(b.set_workspace_mode(GROUP, mode, app))
                });
                t.settle();
                b5_selected(t);
            }
        },
    );
}

/// A draft never extends live trading controls. Both placed tabs count even when
/// covered, including after editing one command without replacing the panel.
#[test]
fn slot_visibility_follows_the_real_tab_and_the_published_definition() {
    run(
        concat!(
            module_path!(),
            "::slot_visibility_follows_the_real_tab_and_the_published_definition"
        ),
        |t| {
            let first = KeySlot::OrderSize(4);
            let second = KeySlot::SellPreset(4);
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            edit(t, EditOp::Add(BlockKind::Button));
            configure(t, "Button", ButtonAction::Key(first));
            edit(
                t,
                EditOp::Place {
                    source: Source::New(BlockKind::Button),
                    target: Target::Tab {
                        strip: "Button".into(),
                        index: 1,
                    },
                },
            );
            let other = act(t, |s, _, cx| {
                s.editing
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .record
                    .draft
                    .view()
                    .dock
                    .panel_names()
                    .into_iter()
                    .find(|name| name != "Button")
                    .unwrap()
            });
            configure(t, &other, ButtonAction::Key(second));
            type_name(t, "Two slots");
            assert!(slots(t).is_empty());
            act(t, save);
            drain(t);
            assert_eq!(slots(t), [first, second].into());
            act(t, |s, w, c| {
                s.dock.update(c, |dock, cx| {
                    assert!(dock.activate_panel_by_name("Button", w, cx))
                })
            });
            assert_eq!(slots(t), [first, second].into());
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            configure(t, "Button", ButtonAction::Key(KeySlot::OrderSize(2)));
            assert_eq!(slots(t), [first, second].into());
            act(t, save);
            drain(t);
            assert_eq!(slots(t), [KeySlot::OrderSize(2), second].into());
            act(t, |s, w, c| {
                s.dock.update(c, |dock, cx| {
                    assert!(dock.activate_panel_by_name(&other, w, cx))
                })
            });
            assert_eq!(slots(t), [KeySlot::OrderSize(2), second].into());
        },
    );
}

/// The real marked market must never override an empty draft, and a newly inserted
/// preview chart can supply a caption without registering itself for trading.
#[test]
fn button_preview_uses_only_charts_in_the_draft() {
    use crate::shell::own_button::ButtonState;
    run(
        concat!(
            module_path!(),
            "::button_preview_uses_only_charts_in_the_draft"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let mut blocks = copies::charts(mode);
            let other = blocks.entries.remove("ChartTabs~copy").unwrap();
            copies::choose(t, mode, &copies::row(&["ChartTabs"]), blocks);
            let button = Button {
                action: Some(ButtonAction::Key(KeySlot::NewLong)),
                ..Default::default()
            };
            let resolve = |t: &Terminal| {
                t.backend
                    .read_with(&t.cx, |b, _| ButtonState::resolve(&button, GROUP, b))
            };
            assert_eq!(resolve(t).reach, "XALPHA");
            act(t, |s, w, c| open(s, Entry::Current, w, c));
            edit(t, EditOp::Add(BlockKind::Button));
            configure(t, "Button", ButtonAction::Key(KeySlot::NewLong));
            edit(t, EditOp::Remove("ChartTabs".into()));
            let missing = resolve(t);
            assert_eq!(missing.reason.as_deref(), Some("No chart"));
            assert!(missing.reach.is_empty() && !missing.enabled());
            edit(t, EditOp::Add(BlockKind::Chart));
            let name = t.with_shell(|s, _, cx| {
                s.editing
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .record
                    .draft
                    .view()
                    .dock
                    .panel_names()
                    .into_iter()
                    .find(|name| name.starts_with("ChartTabs"))
                    .unwrap()
            });
            edit(
                t,
                EditOp::SetBlock {
                    name,
                    entry: Box::new(other),
                },
            );
            let draft = resolve(t);
            assert_eq!(draft.reach, "XBETA", "{draft:?}");
            assert!(!draft.enabled());
            assert_eq!(
                t.backend.read_with(&t.cx, |b, _| b.preset_charts[GROUP]
                    .active()
                    .unwrap()
                    .market
                    .clone()),
                (1, MARKET.into())
            );
            act(t, cancel);
            assert_eq!(resolve(t).reach, "XALPHA");
        },
    );
}

/// Deliver real pointer events. A stale hit must not open either the old or the new window.
#[test]
fn a_live_button_requires_the_same_library_entry_at_click_time() {
    run(
        concat!(
            module_path!(),
            "::a_live_button_requires_the_same_library_entry_at_click_time"
        ),
        |t| {
            act(t, |s, w, c| open(s, Entry::New { empty: true }, w, c));
            edit(t, EditOp::Add(BlockKind::Button));
            let id = configure(t, "Button", ButtonAction::Window(WindowAction::Settings));
            type_name(t, "Launcher");
            act(t, save);
            drain(t);
            let mut v = VisualTestContext::from_window(t.window.into(), &t.cx);
            let at = v
                .debug_bounds("own-button-face")
                .expect("visible button")
                .center();
            let zoom = v.update(|w, _| w.content_zoom());
            let at = at.map(|x| x * zoom);
            // Fixture startup and the preset install can send ordinary subscription requests.
            // Count only the commands produced by the pointer sequence below.
            moon_core::session::take_sent_core_commands();
            v.simulate_mouse_move(at, None, Modifiers::none());
            v.simulate_mouse_down(at, gpui::MouseButton::Left, Modifiers::none());
            let before = t.backend.update(&mut t.cx, |b, _| {
                assert!(b.presets.library.get(id).is_some());
                std::mem::take(&mut b.presets.library)
            });
            v.simulate_mouse_up(at, gpui::MouseButton::Left, Modifiers::none());
            t.settle();
            let stale = moon_core::session::take_sent_core_commands();
            assert!(stale.is_empty(), "stale click sent {stale:?}");
            t.backend.update(&mut t.cx, |b, cx| {
                assert!(b.settings_window.is_none());
                b.presets.library = before;
                cx.notify();
            });
            t.settle();
            v.simulate_click(at, Modifiers::none());
            t.settle();
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.settings_window.is_some())
            );
            let sent = moon_core::session::take_sent_core_commands();
            assert!(sent.is_empty(), "launcher sent {sent:?}");
        },
    );
}
