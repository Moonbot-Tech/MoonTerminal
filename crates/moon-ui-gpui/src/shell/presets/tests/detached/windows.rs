//! Native detachments must survive multiple managed desktops and a process restart.

use super::*;
use moon_core::config::{
    layout::GeomRect,
    presets::{DockEngine, PresetWindow, Sections, WindowsSection},
};
use uuid::Uuid;

/// An editor desktop with a separate panel and an ordinary main slot for Orders.
fn desktop(t: &mut Terminal, panel: &str, number: u128) -> PresetId {
    let dock = |name| PresetTopology {
        engine: Some(DockEngine::Editor),
        center: crate::shell::presets::tests::panel(name),
        ..Default::default()
    };
    let section = WindowsSection {
        main: None,
        windows: vec![PresetWindow {
            id: Uuid::from_u128(number),
            enabled: true,
            name: None,
            rect: GeomRect {
                x: 45,
                y: 80,
                w: 630,
                h: 440,
                maximized: false,
                fullscreen: false,
                display_uuid: None,
            },
            dock: dock(panel),
        }],
    };
    let p = user::snapshot(
        panel,
        PresetMode::Manual,
        Sections::from([
            ("manual_dock".into(), json!(dock("Orders"))),
            ("windows".into(), json!(section)),
        ]),
    )
    .unwrap();
    t.backend.update(&mut t.cx, |b, _| {
        b.presets
            .add_user(&paths::user_presets_dir(), p, &[], false)
            .unwrap()
    })
}

/// The native set is counted independently of the journal and the registered handle list.
fn one(t: &Terminal) -> gpui::AnyWindowHandle {
    t.cx.update(|app| {
        let others = app
            .windows()
            .into_iter()
            .filter(|w| w.window_id() != t.window.window_id())
            .collect::<Vec<_>>();
        assert_eq!(others.len(), 1);
        others[0]
    })
}

/// The first desktop is restored byte for byte, and only its own slot can repin the panel.
#[test]
fn orders_news_and_back_after_a_restart() {
    isolated(
        concat!("windows::", "orders_news_and_back_after_a_restart"),
        || {
            let mut t = Terminal::start();
            let classic = PresetId::builtin(CLASSIC);
            let before = t.topology();
            t.detach("Orders");
            let saved = t.backend.read_with(&t.cx, |b, _| json!(b.detached));
            let news = desktop(&mut t, "News", 1);
            let report = desktop(&mut t, "Report", 2);
            let detached = one(&t);
            t.choose(&news);
            assert!(t.docked("Orders") && t.is_open("News"));
            assert_ne!(one(&t), detached);
            t.choose(&report);
            assert!(t.is_open("Report") && !t.is_open("News"));
            let mut t = t.restart();
            assert!(t.docked("Orders") && t.is_open("Report"));
            one(&t);
            t.choose(&news);
            assert!(t.is_open("News") && !t.is_open("Report"));
            t.choose(&classic);
            assert!(t.is_open("Orders") && !t.docked("Orders"));
            assert_eq!(t.backend.read_with(&t.cx, |b, _| json!(b.detached)), saved);
            one(&t);
            t.close("Orders");
            assert_same(&t.topology(), &before, "returned slot");
        },
    );
}

/// Switching between ordinary presets must not touch the live window or create new journal data.
#[test]
fn plain_presets_do_not_take_the_desktop() {
    isolated(
        concat!("windows::", "plain_presets_do_not_take_the_desktop"),
        || {
            let mut t = Terminal::start();
            t.detach("Orders");
            let handle = one(&t);
            for id in ["scalping", CLASSIC] {
                t.choose(&PresetId::builtin(id));
                assert_eq!(one(&t), handle);
                let captured = t.act(|s, w, c| s.preset_snapshot(w, c).unwrap());
                assert!(
                    !captured.contains_key("windows") && !captured.contains_key("auto_windows")
                );
                t.backend.read_with(&t.cx, |b, _| {
                    assert!(b.presets.groups[GROUP].live_manual.window_session.is_none());
                });
            }
        },
    );
}

/// Repeated switches must not leak callbacks or lose the user's original desktop.
#[test]
fn a_hundred_switches_preserve_a_single_detached_panel() {
    isolated(
        concat!(
            "windows::",
            "a_hundred_switches_preserve_a_single_detached_panel"
        ),
        || {
            let mut t = Terminal::start();
            let news = desktop(&mut t, "News", 1);
            let classic = PresetId::builtin(CLASSIC);
            t.detach("Orders");
            for _ in 0..50 {
                t.choose(&news);
                assert!(t.docked("Orders") && t.is_open("News"));
                let managed = one(&t);
                t.choose(&classic);
                assert!(!t.docked("Orders") && t.is_open("Orders"));
                assert_ne!(one(&t), managed);
            }
            t.close("Orders");
        },
    );
}
