//! Action dispatch against the actual window, chart publications and isolated core channels.

use gpui::{AnyWindowHandle, App, KeyDownEvent, Keystroke, PlatformInput, Window};
use moon_core::config::{KeySlot, WorkspaceMode};
use moon_core::session::take_sent_core_commands;

use super::{Activation, ButtonState, run};
use crate::hotkeys::{self, HotkeyAction as A, Step};
use crate::shell::editor::gate;
use crate::shell::presets::tests::{copies, terminal::Terminal};
use crate::test_support::fixtures;
use moon_core::config::presets::{actions::ButtonAction, library::Button};

mod blocks;
mod commands;
mod destinations;
mod failures;
mod refusals;
pub(in crate::shell) mod rows;

const GROUP: &str = "UNIT_01";
const A_MARKET: &str = "XALPHAUSDT";

/// Only one face per address takes the market lock until the next catalogue arrives.
#[test]
fn repeated_faces_share_one_label_per_group_and_market() {
    let mut labels = super::CoinLabels::default();
    let miss = || -> String { panic!("repeated label lookup") };
    assert_eq!(
        labels.coin(GROUP, 1, A_MARKET, || "XALPHA".into()),
        "XALPHA"
    );
    assert_eq!(labels.coin(GROUP, 1, A_MARKET, miss), "XALPHA");
    assert_eq!(
        labels.coin("UNIT_02", 1, A_MARKET, || "OTHER".into()),
        "OTHER"
    );
    assert_eq!(labels.coin(GROUP, 1, A_MARKET, miss), "XALPHA");
    assert_eq!(labels.coin(GROUP, 2, A_MARKET, || "NEW".into()), "NEW");
    assert_eq!(labels.coin(GROUP, 2, "XBETAUSDT", String::new), "XBETAUSDT");
    assert!(labels.clear());
    assert!(!labels.clear());
    assert_eq!(
        labels.coin(GROUP, 2, "XBETAUSDT", || "XBETA".into()),
        "XBETA"
    );
    assert_eq!(labels.coin(GROUP, 2, "XBETAUSDT", miss), "XBETA");
}

/// A price tick keeps the label hot. A new catalogue must replace even an
/// already painted fallback for exactly the same core and raw market.
#[test]
fn a_catalogue_publication_replaces_the_fallback_on_the_same_market() {
    terminal(
        concat!(
            module_path!(),
            "::a_catalogue_publication_replaces_the_fallback_on_the_same_market"
        ),
        |t| {
            let slot = button(KeySlot::CancelBuy);
            t.backend.update(&mut t.cx, |b, cx| {
                let labels = &b.own_button_labels;
                assert_eq!(labels.coin(GROUP, 1, A_MARKET, String::new), A_MARKET);
                assert_eq!(labels.coin("UNIT_02", 1, "@101", String::new), "@101");
                b.market_data_revision.update(cx, |_, c| c.notify());
            });
            assert_eq!(face(t, &slot).reach, A_MARKET);
            t.backend.update(&mut t.cx, |b, cx| {
                b.market_catalog_revision.update(cx, |_, c| c.notify());
            });
            t.settle();
            assert_eq!(face(t, &slot).reach, "XALPHA");
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(
                    b.own_button_labels
                        .coin("UNIT_02", 1, "@101", || "XINDEX".into()),
                    "XINDEX"
                );
            });
        },
    );
}

/// Open a real group with three synthetic sessions and deterministic quotes.
fn terminal(test: &str, check: fn(&mut Terminal)) {
    terminal_with_peer(test, None, check);
}

/// Assign the middle session to the optional peer before the backend resolves group ownership.
fn terminal_with_peer(test: &str, peer: Option<&'static str>, check: fn(&mut Terminal)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _locale = crate::test_locale::force("en");
            let mut cx = Terminal::app();
            let mut cfg = fixtures::app_config(3);
            if let Some(peer) = peer {
                cfg.servers[1].group = peer.into();
            }
            let backend = cx.update(|app| fixtures::synthetic_backend(cfg, app));
            cx.update(|app| crate::startup::boot::install_key_interceptor(&backend, app));
            backend.update(&mut cx, |b, _| {
                copies::seed(b);
                // The general layout fixture uses each core's ID as a venue code.
                // Code 1 is delisted. Both order-entry directions need a live venue type.
                b.session.seed_venue(
                    1,
                    moon_core::venue::CoreVenue::from_id(moon_core::feed::ExchangeId::new(4)),
                    "USDT",
                );
                for group in std::iter::once(GROUP).chain(peer) {
                    b.layout
                        .workspace_mode_by_group
                        .insert(group.into(), WorkspaceMode::Classic);
                    b.presets.group_mut(group);
                }
                b.presets_writable = true;
                b.auto_dock_automatic_persistence_allowed = true;
            });
            let mut t = Terminal::open(
                cx,
                backend,
                GROUP,
                [1600., 900.],
                Some((1, A_MARKET.into())),
            );
            if let Some(peer) = peer {
                t.open_peer(peer, [1600., 900.]);
            }
            crate::test_support::HOVERED.set(None);
            take_sent_core_commands();
            check(&mut t);
            if peer.is_some() {
                // Switching both groups to AUTO parks a chart stack until the book timer fires.
                t.cx.executor()
                    .advance_clock(std::time::Duration::from_secs(5));
                t.cx.run_until_parked();
            }
            crate::test_support::HOVERED.set(None);
        });
    });
}

/// Run an event without leasing the Shell, as a panel click would.
fn event<R>(t: &mut Terminal, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
    AnyWindowHandle::from(t.window)
        .update(&mut t.cx, |_, w, c| f(w, c))
        .unwrap()
}

/// A library entry has a stable key slot even when the shortcut is unassigned.
fn button(slot: KeySlot) -> Button {
    Button {
        action: Some(ButtonAction::Key(slot)),
        ..Default::default()
    }
}

/// Read from the same publication that the button in the dock can see.
fn face(t: &Terminal, button: &Button) -> ButtonState {
    t.backend
        .read_with(&t.cx, |b, _| ButtonState::resolve(button, GROUP, b))
}

/// Retain the rendered activation across changes that might invalidate its target.
fn paint(t: &Terminal, button: &Button) -> Activation {
    let state = face(t, button);
    state
        .activation
        .unwrap_or_else(|| panic!("{}", state.tooltip))
}

/// Deliver the button callback with the current library entry and the retained face.
fn click(t: &mut Terminal, button: &Button, activation: Activation) {
    let backend = t.backend.clone();
    event(t, |w, c| run(button, activation, &backend, w, c));
}

/// Run either the button callback or an actual key-down through the live group root.
fn press(t: &mut Terminal, slot: KeySlot, key: bool) {
    if key {
        key_in(t, slot, t.window.into());
    } else {
        let button = button(slot);
        let activation = paint(t, &button);
        click(t, &button, activation);
    }
}

/// A shortcut in a detached chart uses that host's key policy.
fn key_in(t: &mut Terminal, slot: KeySlot, handle: AnyWindowHandle) {
    let binding = "ctrl-alt-shift-f12";
    t.backend.update(&mut t.cx, |b, _| {
        let keys = &mut b.config.hotkeys;
        for other in KeySlot::all() {
            if keys.key(other) == binding {
                keys.set_key(other, String::new());
            }
        }
        keys.set_key(slot, binding.into());
        assert_eq!(keys.key(slot), binding);
    });
    handle
        .update(&mut t.cx, |_, window, cx| {
            let result = window.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse(binding).unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            assert!(!result.propagate, "{slot:?}");
        })
        .unwrap();
}

/// Shift needs both phases, Join needs two real sells and Panic reads the retained lines.
fn orders(b: &mut crate::Backend, core: u64, market: &str, armed: bool) {
    let rows: Vec<_> = ["BuySet", "SellSet", "SellSet"]
        .into_iter()
        .enumerate()
        .map(|(i, status)| {
            let mut row = fixtures::order_row(i, &[]);
            row.market = market.to_owned();
            row.status = status.into();
            row.emulator = false;
            row.panic_sell = armed && i == 1;
            row
        })
        .collect();
    b.session
        .store_mut()
        .core_mut(core)
        .unwrap()
        .apply(moon_core::feed::FeedMsg::Orders(rows.into()));
}

/// A correct painted target is insufficient if the command reached a different session.
#[track_caller]
fn accepted(core: u64, market: &str, kind: &str) -> String {
    let sent = take_sent_core_commands();
    assert_eq!(
        sent.len(),
        1,
        "{kind}: {sent:?}, warnings: {:?}",
        hotkeys::WARNED.take()
    );
    assert_eq!(sent[0].core, core, "{kind}: {sent:?}");
    assert!(sent[0].command.starts_with(kind), "{sent:?}");
    assert!(sent[0].command.contains(market), "{sent:?}");
    sent[0].command.clone()
}

/// A disabled control must not hand a stale callback a new recipient.
fn disabled(state: ButtonState, reason: &str) {
    assert!(!state.enabled(), "{state:?}");
    assert_eq!(state.reason.as_deref(), Some(reason));
    assert!(state.tooltip.contains(reason));
}

/// The button, the menu and the editor must agree on scope even under a custom label.
#[test]
fn faces_name_the_real_recipient_and_explain_missing_targets() {
    terminal(
        concat!(
            module_path!(),
            "::faces_name_the_real_recipient_and_explain_missing_targets"
        ),
        |t| {
            disabled(face(t, &Button::default()), "Choose an action");
            let mut panic = button(KeySlot::PanicSell);
            let plain = face(t, &panic);
            assert_eq!(plain.text(), "Panic Sell · XALPHA");
            assert_eq!(plain.tooltip, "Panic Sell · XALPHA · CORE_A");
            assert!(plain.enabled());
            panic.label = Some("Exit".into());
            let custom = face(t, &panic);
            assert_eq!(custom.text(), "Exit · Panic Sell · XALPHA");
            assert_eq!(custom.tooltip, format!("Exit · {}", plain.tooltip));
            panic.label = Some("Panic Sell".into());
            assert_eq!(face(t, &panic).text(), plain.text());
            let mut local = button(KeySlot::ChartShot);
            local.label = Some("Snapshot".into());
            assert_eq!(face(t, &local).text(), "Snapshot");
            t.backend.update(&mut t.cx, |b, _| {
                b.set_active_trade_core(GROUP, 2);
                b.config.hotkeys.split_parts = 7;
            });
            assert_eq!(face(t, &button(KeySlot::CancelAllBuys)).reach, "CORE_B");
            assert_eq!(
                face(t, &button(KeySlot::CancelAllBuysAllCores)).reach,
                "All cores"
            );
            assert_eq!(face(t, &button(KeySlot::OrderSize(2))).reach, "group");
            assert_eq!(face(t, &button(KeySlot::SellPreset(4))).reach, "group");
            assert_eq!(
                face(t, &button(KeySlot::SplitOrder)).text(),
                "Split Order 3 · XALPHA"
            );
            assert_eq!(
                face(t, &button(KeySlot::SplitOrderX)).text(),
                "Split Order X (7) · XALPHA"
            );
            t.backend.update(&mut t.cx, |b, _| {
                b.preset_charts
                    .get_mut(GROUP)
                    .unwrap()
                    .by_name
                    .get_mut("ChartTabs")
                    .unwrap()
                    .visible = false;
            });
            disabled(face(t, &panic), "No chart");
            panic.label = Some("Cancel Buy".into());
            assert_eq!(face(t, &panic).text(), "Cancel Buy · Panic Sell");
            assert!(face(t, &button(KeySlot::CancelAllBuys)).enabled());
            assert!(
                !face(t, &button(KeySlot::SellsToRect))
                    .tooltip
                    .contains("XALPHA")
            );
        },
    );
}

/// A repeated destructive key must be consumed before it can send another command.
/// The unedited window with no hover is the control for every edited-window refusal.
#[test]
fn existing_keys_keep_their_repeat_and_editor_policy() {
    terminal(
        concat!(
            module_path!(),
            "::existing_keys_keep_their_repeat_and_editor_policy"
        ),
        |t| {
            let backend = t.backend.clone();
            let mut actions = backend.read_with(&t.cx, |b, _| {
                KeySlot::all()
                    .into_iter()
                    .map(|slot| hotkeys::action_of(slot, &b.config.hotkeys))
                    .collect::<Vec<_>>()
            });
            actions.extend(hotkeys::DISPATCH.iter().filter_map(|step| match step {
                Step::Builtin(key) => Some(key.action),
                Step::Slot(_) => None,
            }));
            event(t, |w, c| {
                assert!(!hotkeys::chart_hovered(&backend, c));
                for &action in &actions {
                    let absorbs = match action {
                        A::OrderSize(_)
                        | A::SellPreset(_)
                        | A::ManualStrategy(_)
                        | A::CancelBuy
                        | A::CancelAllBuys
                        | A::FigDelete
                        | A::CancelHoveredOrder
                        | A::SwitchCharts
                        | A::ScalePlus
                        | A::ScaleMinus
                        | A::SuperZoomIn
                        | A::SuperZoomOut
                        | A::CenterChart
                        | A::CloseAllCharts
                        | A::ResetWindows => false,
                        A::PanicSell
                        | A::PanicSellOne
                        | A::JoinSells
                        | A::ShiftOrder { .. }
                        | A::ClickImmunity { .. }
                        | A::SplitOrder { .. }
                        | A::NewLong
                        | A::NewShort
                        | A::CancelAllBuysAllCores
                        | A::SellsToRect
                        | A::SwitchFigure
                        | A::FigTool(_)
                        | A::FigAlert
                        | A::FigUndo
                        | A::ToggleLive
                        | A::ChartShot
                        | A::ReportProblem
                        | A::StepChartTab { .. }
                        | A::CloseActiveChart => true,
                    };
                    assert!(
                        !hotkeys::pre_dispatch(action, false, &backend, w, c),
                        "{action:?}"
                    );
                    assert_eq!(
                        hotkeys::pre_dispatch(action, true, &backend, w, c),
                        absorbs,
                        "{action:?}"
                    );
                }
                gate::begin(&backend, w, c, None);
                for &action in &actions {
                    assert!(
                        hotkeys::pre_dispatch(action, false, &backend, w, c),
                        "{action:?}"
                    );
                }
                assert!(take_sent_core_commands().is_empty());
                gate::end(&backend, w, c);
            });
        },
    );
}
