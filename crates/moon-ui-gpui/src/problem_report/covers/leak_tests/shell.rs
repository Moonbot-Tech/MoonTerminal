//! A composed group checks the header preset, selected core and user chart tab in one draw.

use super::{Surface, draw, fixtures};
use crate::persistence::chart_persist::ChartTabSpec;
use gpui::AppContext;
use moon_core::config::{
    ChartBucket,
    presets::{PresetMode, user},
};

/// Use the same synthetic main window for the native receipt and headless geometry checks.
pub(in crate::problem_report) fn fixture(
    suffix: char,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> (
    gpui::Entity<crate::shell::Shell>,
    gpui::Entity<crate::Backend>,
) {
    let backend = super::super::tests::dock_backend(suffix == 'B', cx);
    let group = "UNIT_01";
    backend.update(cx, |b, _| {
        *b.session.store_mut() = fixtures::core_store(1, 0, 0, 1, 0);
        super::assets::seed(
            b.session.store_mut().core_mut(1).expect("fixture"),
            suffix,
            false,
        );
        let mut tab = ChartTabSpec::new(group.into(), 100_000, ChartBucket::Shared);
        tab.custom_label = Some(format!("TAB_{suffix}"));
        tab.custom_coins = Some(vec![(1, "XALPHAUSDT".into())]);
        b.chart_specs.push(tab);
        b.set_order_size_value(group, 0, if suffix == 'A' { 731. } else { 732. });
    });
    let shell = cx.new(|cx| {
        crate::shell::Shell::new(
            backend.clone(),
            group.into(),
            None,
            0.,
            Default::default(),
            window,
            cx,
        )
    });
    backend.update(cx, |b, _| {
        let mode = b.workspace_mode(group).into();
        let preset = user::snapshot(&format!("SET_{suffix}"), mode, Default::default())
            .expect("user preset");
        match mode {
            PresetMode::Manual => b.presets.group_mut(group).active_manual = preset.id.clone(),
            PresetMode::Auto => b.presets.active_auto = preset.id.clone(),
        }
        b.presets.users.push(preset);
        b.opening_group_windows.remove(group);
        b.group_windows.insert(
            group.into(),
            window.window_handle().downcast().expect("group root"),
        );
    });
    (shell, backend)
}

/// Check named private fields independently of the clock and FPS that also move between draws.
pub(super) fn check() {
    for scale in [1., 1.5, 2.] {
        let draw_main = |suffix| {
            draw(scale, |window, cx| {
                Surface::Shell(fixture(suffix, window, cx).0)
            })
        };
        let long = draw_main('L');
        for suffix in ['A', 'B'] {
            let frame = draw_main(suffix);
            let sums = |draw: &super::Draw| {
                draw.plates
                    .iter()
                    .filter(|plate| plate.kind == super::Kind::Sum)
                    .copied()
                    .collect::<std::collections::HashSet<_>>()
            };
            assert_eq!(
                sums(&frame),
                sums(&long),
                "main window amount widths at {scale}"
            );
            let [free, total, preset] = if suffix == 'A' {
                ["825.0", "1 237.5 USDT", "731"]
            } else {
                ["845.0", "1 267.5 USDT", "732"]
            };
            for token in [
                format!("CORE_{suffix}"),
                format!("SET_{suffix}"),
                format!("TAB_{suffix}"),
                free.into(),
                total.into(),
                preset.into(),
            ] {
                let matching: Vec<_> = frame
                    .glyphs
                    .iter()
                    .filter(|g| g.text.contains(&token))
                    .collect();
                assert!(
                    !matching.is_empty(),
                    "group at {scale} omitted {token}: {:?}",
                    frame
                        .glyphs
                        .iter()
                        .map(|g| &g.text)
                        .collect::<std::collections::HashSet<_>>()
                );
                for glyph in matching {
                    assert!(
                        frame.covers(glyph),
                        "group at {scale}: {glyph:?} outside {:?}",
                        frame.plates
                    );
                }
            }
        }
    }
}
