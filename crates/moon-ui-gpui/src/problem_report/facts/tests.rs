//! A live secondary inherits the owner's public identity until that actual handle closes.

use super::{Layout, Window, window_source};
use crate::{
    problem_report::covers::{ReportWindow, kind_of},
    shell::presets::tests::windows::{run, save, secondary, separate},
};
use moon_core::config::presets::PresetMode;

/// The picture and the source description must authorize the same personal desktop.
#[test]
fn preset_dock_is_a_group_source_only_while_owned() {
    run(
        concat!(
            module_path!(),
            "::preset_dock_is_a_group_source_only_while_owned"
        ),
        |t| {
            let home = t.backend.read_with(&t.cx, |b, _| {
                b.presets.active("UNIT_01", PresetMode::Manual)
            });
            let id = save(
                t,
                PresetMode::Manual,
                &["Orders"],
                Default::default(),
                Some(vec![separate(1, &["Report"])]),
            );
            t.open_peer("UNIT_02", [1450., 800.]);
            t.choose(&id);
            let host = secondary(t)[0];
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(kind_of(b, host), ReportWindow::Group);
                assert!(matches!(
                    window_source(b, host.window_id()),
                    Window::Main {
                        mode: PresetMode::Manual,
                        layout: Layout::Personal
                    }
                ));
            });
            let guard = t.backend.update(&mut t.cx, |b, _| {
                b.preset_guards.hold(Some("UNIT_02".into()))
            });
            t.choose(&home);
            assert_eq!(secondary(t), [host]);
            t.backend.read_with(&t.cx, |b, _| {
                assert!(b.preset_windows.live.contains_key(&host.window_id()));
                assert_eq!(kind_of(b, host), ReportWindow::Never);
                assert!(!matches!(
                    window_source(b, host.window_id()),
                    Window::Main { .. }
                ));
            });
            drop(guard);
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(120));
            t.settle();
            assert!(secondary(t).is_empty());
            t.backend.read_with(&t.cx, |b, _| {
                assert_eq!(kind_of(b, host), ReportWindow::Never);
                assert!(!matches!(
                    window_source(b, host.window_id()),
                    Window::Main { .. }
                ));
            });
        },
    );
}
