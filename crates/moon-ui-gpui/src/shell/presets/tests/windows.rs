//! Native preset hosts exercised through the picker, real group shells and synthetic cores.

use gpui::{AnyWindowHandle, KeyDownEvent, Keystroke, PlatformInput, VisualTestContext};
use moon_core::config::layout::GeomRect;
use moon_core::config::presets::{
    PresetId, PresetMode, PresetWindow, Sections, WindowsSection, sections::blocks::BlocksSection,
    user,
};
use moon_core::config::{KeySlot, WorkspaceMode, paths};
use moon_core::session::take_sent_core_commands;
use serde_json::json;
use uuid::Uuid;

use super::{copies, terminal::Terminal};
use crate::test_support::{HOVERED, fixtures};

mod attachment;
mod buttons;
mod content;
mod gate;
mod owners;
mod persistence;
mod routing;
mod system;

const GROUP: &str = "UNIT_01";
const PEER: &str = "UNIT_02";
const FIRST: &str = "ChartTabs";
const OTHER: &str = "ChartTabs~copy";
const BINDING: &str = "ctrl-alt-shift-f12";

/// Use the actual dock and key interceptor, but never a live connection or a shared profile.
pub(crate) fn run(test: &str, check: fn(&mut Terminal)) {
    fixtures::in_own_data_dir(test, || {
        fixtures::on_visual_stack(move || {
            let _locale = crate::test_locale::force("en");
            let mut cx = Terminal::app();
            let backend = cx.update(|app| fixtures::backend_with_cores(11, app));
            cx.update(|app| crate::startup::boot::install_key_interceptor(&backend, app));
            backend.update(&mut cx, |b, _| {
                copies::seed(b);
                b.session.store_mut().ensure(11);
                b.session.store_mut().core_mut(11).unwrap().apply(
                    moon_core::feed::FeedMsg::Status(moon_core::feed::ConnStatus::Ready),
                );
                copies::seed_markets(b, 11);
                for group in [GROUP, PEER] {
                    b.layout
                        .workspace_mode_by_group
                        .insert(group.into(), WorkspaceMode::Classic);
                    b.presets.group_mut(group);
                }
                b.presets_writable = true;
                b.auto_dock_automatic_persistence_allowed = true;
                b.config.hotkeys.set_key(KeySlot::CancelBuy, BINDING.into());
            });
            let mut t = Terminal::open(cx, backend, GROUP, [1600., 900.], None);
            HOVERED.set(None);
            take_sent_core_commands();
            check(&mut t);
            HOVERED.set(None);
        })
    });
}

/// Supply a disconnected identity so the work area must be resolved at open time.
pub(crate) fn separate(id: u128, panels: &[&str]) -> PresetWindow {
    PresetWindow {
        id: Uuid::from_u128(id),
        name: None,
        enabled: true,
        rect: GeomRect {
            x: 32,
            y: 64,
            w: 920,
            h: 510,
            maximized: false,
            fullscreen: false,
            display_uuid: Some(Uuid::from_u128(42)),
        },
        dock: copies::row(panels),
    }
}

/// Persist through the normal validator so impossible host configurations never reach a test.
pub(crate) fn save(
    t: &mut Terminal,
    mode: PresetMode,
    main: &[&str],
    blocks: BlocksSection,
    windows: Option<Vec<PresetWindow>>,
) -> PresetId {
    let (dock, settings, hosts) = match mode {
        PresetMode::Manual => ("manual_dock", "blocks", "windows"),
        PresetMode::Auto => ("auto_dock", "auto_blocks", "auto_windows"),
    };
    let mut sections = Sections::from([
        (dock.into(), json!(copies::row(main))),
        (settings.into(), json!(blocks)),
    ]);
    if let Some(windows) = windows {
        sections.insert(
            hosts.into(),
            json!(WindowsSection {
                main: None,
                windows
            }),
        );
    }
    let p = user::snapshot("Desktop", mode, sections).unwrap();
    t.backend.update(&mut t.cx, |b, _| {
        b.presets
            .add_user(&paths::user_presets_dir(), p, &[], false)
            .unwrap()
    })
}

/// Count physical hosts independently of any application-side window registry.
pub(crate) fn secondary(t: &Terminal) -> Vec<AnyWindowHandle> {
    t.cx.update(|app| {
        let b = t.backend.read(app);
        app.windows()
            .into_iter()
            .filter(|w| {
                !b.group_windows
                    .values()
                    .any(|g| g.window_id() == w.window_id())
            })
            .collect()
    })
}

/// Drive the GPUI dispatch tree, including capture listeners and focus recovery.
fn press(t: &mut Terminal, target: AnyWindowHandle, raw: &str, is_held: bool) {
    let mut visual = VisualTestContext::from_window(target, &t.cx);
    visual.update(|w, _| w.refresh());
    visual.simulate_frame();
    target
        .update(&mut t.cx, |_, w, cx| {
            let result = w.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse(raw).unwrap(),
                    is_held,
                    prefer_character_input: false,
                }),
                cx,
            );
            assert!(!result.propagate, "{raw}");
        })
        .unwrap();
    t.settle();
}

/// An absent host, an ignored disabled flag or a cascade onto the wrong display breaks this.
#[test]
fn restores_only_enabled_hosts_and_retires_them_on_exit() {
    run(
        concat!(
            module_path!(),
            "::restores_only_enabled_hosts_and_retires_them_on_exit"
        ),
        |t| {
            let original = t
                .backend
                .read_with(&t.cx, |b, _| b.presets.active(GROUP, PresetMode::Manual));
            let mut off = separate(2, &["News"]);
            off.enabled = false;
            let id = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                BlocksSection::default(),
                Some(vec![separate(1, &["Report"]), off]),
            );
            t.choose(&id);
            let hosts = secondary(t);
            assert_eq!(hosts.len(), 1);
            hosts[0]
                .update(&mut t.cx, |_, w, cx| {
                    assert_eq!(
                        w.display(cx).unwrap().id(),
                        cx.primary_display().unwrap().id()
                    );
                    let work = cx.primary_display().unwrap().visible_bounds();
                    let bounds = w.bounds();
                    assert!(bounds.origin.x >= work.origin.x && bounds.origin.y >= work.origin.y);
                    assert!(bounds.right() <= work.right() && bounds.bottom() <= work.bottom());
                })
                .unwrap();
            let saved = |t: &Terminal| {
                t.backend.read_with(&t.cx, |b, _| {
                    b.presets.groups[GROUP]
                        .live_manual
                        .window_session
                        .as_ref()
                        .unwrap()
                        .open[0]
                        .window
                        .rect
                })
            };
            let wish = separate(1, &["Report"]).rect;
            assert_eq!(saved(t), wish);
            t.cx.simulate_window_move(hosts[0], gpui::point(gpui::px(100.), gpui::px(120.)));
            t.settle();
            assert_eq!(saved(t), wish);
            t.choose(&original);
            assert!(secondary(t).is_empty());
        },
    );
}

/// A key over blank space and the chart gesture must both use this physical window's chart.
#[test]
fn chart_click_and_keyboard_agree_on_the_focused_host() {
    run(
        concat!(
            module_path!(),
            "::chart_click_and_keyboard_agree_on_the_focused_host"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let id = save(
                t,
                mode,
                &[FIRST],
                copies::charts(mode),
                Some(vec![separate(1, &[OTHER])]),
            );
            t.choose(&id);
            let host = *secondary(t).first().expect("chart window");
            for (window, core, market) in
                [(host, 2, "XBETAUSDT"), (t.window.into(), 1, "XALPHAUSDT")]
            {
                take_sent_core_commands();
                press(t, window, BINDING, false);
                accepted(core, market);
                window
                    .update(&mut t.cx, |_, w, cx| {
                        assert!(crate::hotkeys::dispatch_from_chart(
                            crate::hotkeys::HotkeyAction::CancelBuy,
                            None,
                            &t.backend,
                            w,
                            cx,
                        ));
                    })
                    .unwrap();
                accepted(core, market);
            }
        },
    );
}

/// Check the recipient and market actually accepted by the synthetic session.
fn accepted(core: u64, market: &str) {
    let sent = take_sent_core_commands();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].core, core);
    assert!(sent[0].command.contains("CancelMarketBuys"), "{sent:?}");
    assert!(sent[0].command.contains(market), "{sent:?}");
}

/// Start with a painted child and constrain group recreation to the original owner.
pub(crate) fn before_rebuild(t: &mut Terminal) -> AnyWindowHandle {
    t.backend.update(&mut t.cx, |b, _| {
        b.config.servers.retain(|s| s.group == GROUP)
    });
    let mode = PresetMode::Manual;
    let id = save(
        t,
        mode,
        &[FIRST],
        copies::charts(mode),
        Some(vec![separate(1, &[OTHER])]),
    );
    t.choose(&id);
    secondary(t)[0]
}

/// A fresh Shell must receive the chart command. A stale registry alone cannot answer it.
pub(crate) fn after_rebuild(t: &mut Terminal, old: AnyWindowHandle) {
    t.cx.run_until_parked();
    let (window, shell) = t.backend.read_with(&t.cx, |b, app| {
        let handle = b.group_windows[GROUP];
        let shell = handle
            .read(app)
            .unwrap()
            .view()
            .clone()
            .downcast::<crate::shell::Shell>()
            .ok()
            .unwrap();
        (handle, shell)
    });
    assert_ne!(window.window_id(), t.window.window_id());
    t.window = window;
    t.shell = shell;
    t.settle();
    let hosts = secondary(t);
    assert_eq!(hosts.len(), 1);
    assert_ne!(hosts[0], old);
    take_sent_core_commands();
    press(t, hosts[0], BINDING, false);
    accepted(2, "XBETAUSDT");
}

/// A translated automatic title must give space to both the drag region and the native controls.
/// Resizing its window changes only the issuing terminal's local memory, even at minimum width.
#[test]
fn the_host_header_fits_and_remembers_a_native_resize() {
    use crate::window::preset_window::geometry;
    use gpui::{px, size};
    use moon_core::config::{Language, presets::edit::windows::window_minimum};

    run(
        concat!(
            module_path!(),
            "::the_host_header_fits_and_remembers_a_native_resize"
        ),
        |t| {
            let mode = PresetMode::Manual;
            let mut child = separate(1, &["Report"]);
            child.rect.display_uuid =
                Some(t.cx.update(|app| app.primary_display().unwrap().uuid().unwrap()));
            let [w, h] = t.cx.update(|app| {
                let display = geometry::monitors(app)
                    .into_iter()
                    .find(|m| m.primary)
                    .unwrap();
                window_minimum(
                    &child.dock,
                    crate::shell::presets::windows::divider(),
                    moon_ui::MoonTheme::content_zoom(app),
                    display,
                )
                .unwrap()
            });
            let id = save(
                t,
                mode,
                &["Orders"],
                BlocksSection::default(),
                Some(vec![child]),
            );
            t.choose(&id);
            let host = secondary(t)[0];
            let mut view = VisualTestContext::from_window(host, &t.cx);
            for (width, height) in [(w, h), (782, 463)] {
                view.simulate_resize(size(px(width as f32), px(height as f32)));
                for lang in Language::ALL {
                    rust_i18n::set_locale(lang.code());
                    view.update(|window, _| window.refresh());
                    view.simulate_frame();
                    let title = view.debug_bounds("edit-title").expect("draggable title");
                    let body = view.debug_bounds("preset-window-dock").expect("dock");
                    assert!(!title.is_empty() && !body.is_empty());
                    assert!(title.left() >= px(0.) && title.bottom() <= body.top());
                    assert!(body.left() >= px(0.) && body.right() <= px(width as f32));
                    assert!(body.bottom() <= px(height as f32));
                    if crate::design::show_custom_window_controls() {
                        let buttons = view.debug_bounds("window-controls").expect("controls");
                        assert!(!buttons.is_empty());
                        assert!(title.right() < buttons.left() && buttons.bottom() <= body.top());
                        assert!(buttons.right() <= px(width as f32));
                    }
                }
                t.cx.executor()
                    .advance_clock(std::time::Duration::from_millis(310));
                t.settle();
                t.backend.read_with(&t.cx, |b, _| {
                    let fields = b
                        .presets
                        .resolved(GROUP, &id, |p| crate::shell::presets::factory(mode, p));
                    let set =
                        moon_core::config::presets::sections::windows::effective(&fields, mode)
                            .unwrap()
                            .unwrap();
                    let rect = set.windows[0].rect;
                    assert_eq!((rect.w, rect.h), (width, height));
                });
            }
        },
    );
}
