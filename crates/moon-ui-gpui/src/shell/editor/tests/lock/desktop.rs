//! A native delay must never extend the command lifetime of a removed dock.

use super::*;
use crate::shell::presets::tests::windows::{run, save, secondary, separate};
use gpui::{Modifiers, px, size};
use moon_core::config::presets::{PresetMode, Sections, WindowsSection};
use moon_core_settings::{SharedConfig, core_config_from_proto};

/// Keep an unrelated order guard through a same-selection removal and then a switch.
/// Commands must stop at publication even when the OS still paints the old buttons.
#[test]
fn editor_removal_and_handoff_spend_every_secondary_command() {
    run(
        concat!(
            module_path!(),
            "::editor_removal_and_handoff_spend_every_secondary_command"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let home = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, mode));
            t.open_peer(PEER, WIDTH);
            t.backend.update(&mut t.cx, |b, _| {
                b.session.store_mut().core_mut(2).unwrap().core_config =
                    Some(core_config_from_proto(&SharedConfig::default()));
            });
            let id = save(
                t,
                mode,
                &["ChartTabs"],
                copies::charts(mode),
                Some(vec![separate(
                    1,
                    &["ChartTabs~copy", "Orders", "ExchangeBooks"],
                )]),
            );
            t.choose(&id);
            let child = secondary(t)[0];
            let handle = t.backend.read_with(&t.cx, |b, _| {
                b.preset_windows.live[&child.window_id()].handle
            });
            child
                .update(&mut t.cx, |_, w, _| w.activate_window())
                .unwrap();
            let mut view = visual(t, handle);
            view.simulate_resize(size(px(1560.), px(760.)));
            let book = copies::books(t).remove(0);
            for _ in 0..3 {
                book.update(&mut t.cx, |p, c| {
                    p.probe_book(c);
                    c.notify();
                });
                view.update(|w, c| {
                    w.refresh();
                    let _ = w.draw(c);
                });
                view.simulate_frame();
            }
            let [bid, _] = view.update(|w, c| book.read(c).bid_and_header(3, w.scale_factor()));
            hover(t, handle);
            let plot = detached::chart_at(t, handle, 2, FIXED);
            let cancel = view
                .debug_bounds("chart-action-CancelBuy")
                .expect("visible order control")
                .center();
            take_sent_core_commands();
            view.simulate_mouse_move(cancel, None, Modifiers::none());
            view.simulate_click(cancel, Modifiers::none());
            t.settle();
            accepted(2, FIXED, "CancelMarketBuys");
            let buy = book.read_with(&t.cx, |p, _| p.painted_buy(3));
            assert!(book.update(&mut t.cx, buy));
            accepted(3, FIXED, "PlaceOrder");
            let own = t.window;
            let check = |t: &mut Terminal, view: &mut VisualTestContext| {
                assert_eq!(secondary(t), [child]);
                inert(t, |t| {
                    keys::bindings(t, handle, false);
                    for (point, label) in [(plot, "chart"), (bid, "book"), (cancel, "order button")]
                    {
                        pointer::gestures(view, point, label);
                    }
                    let delayed = book.read_with(&t.cx, |p, _| p.painted_buy(3));
                    assert!(!book.update(&mut t.cx, delayed));
                    bind(t, KeySlot::CancelBuy, BINDING);
                    assert!(key(t, own, BINDING, false));
                    assert!(!t.backend.read_with(&t.cx, |b, _| b.cancel_hold.is_armed()));
                });
            };
            edit(t, own, true);
            check(t, &mut view);
            let guard = t
                .backend
                .update(&mut t.cx, |b, _| b.preset_guards.hold(Some(PEER.into())));
            t.act(|s, w, c| {
                let mut state = s.backend.read(c).presets.clone();
                state.remember(
                    GROUP,
                    &id,
                    Sections::from([("windows".into(), json!(WindowsSection::default()))]),
                );
                s.lease(mode, w, c).publish(state);
            });
            edit(t, own, false);
            t.backend.read_with(&t.cx, |b, _| {
                let image = b.presets.groups[GROUP]
                    .live_manual
                    .window_session
                    .as_ref()
                    .unwrap();
                assert!(image.open.is_empty());
                assert_eq!(image.claim.as_ref().unwrap().preset, id);
                assert!(b.preset_windows.scheduled);
            });
            check(t, &mut view);
            t.choose(&home);
            check(t, &mut view);
            drop(guard);
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(110));
            t.settle();
            assert!(secondary(t).is_empty());
        },
    );
}
