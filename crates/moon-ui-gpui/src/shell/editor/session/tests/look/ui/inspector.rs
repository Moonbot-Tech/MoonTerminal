//! Cross the window zoom once when checking inspector layout and platform input.

use super::*;
use moon_core::config::presets::sections::blocks::BlockSettings;

/// Select the real block in a narrow inspector beside a workspace with its own zoom.
fn inspector(t: &mut Terminal, name: &'static str) -> VisualTestContext {
    t.backend
        .update(&mut t.cx, |b, _| b.layout.editor_pane_width = Some(260.));
    let mode = PresetMode::Manual;
    let mut blocks = BlocksSection::default();
    if name == "ChartTabs" {
        let mut entry = copies::charts(mode).entries.remove(name).unwrap();
        let Some(BlockSettings::Chart(chart)) = &mut entry.settings else {
            panic!("chart fixture");
        };
        chart.strip = Some(false);
        blocks.entries.insert(name.into(), entry);
    }
    copies::choose(t, mode, &copies::row(&[name]), blocks);
    let editor = act(t, |s, w, c| {
        open(s, Entry::Current, w, c);
        s.editing.clone().expect("editing")
    });
    let view = VisualTestContext::from_window(t.window.into(), &t.cx);
    editor.update(&mut t.cx, |e, cx| e.select(Some(name.into()), cx));
    t.settle();
    view
}

/// The inspector uses the application zoom even when adjacent workspace controls shrink or grow.
fn gap(
    t: &mut Terminal,
    v: &mut VisualTestContext,
    left: &'static str,
    right: &'static str,
    expected: f32,
) {
    for percent in [200, 50] {
        let zoom = percent as f32 / 100.;
        edit(
            t,
            EditOp::Look(LookSection::new(Some(UiThemeMode::Obsidian), Some(percent))),
        );
        visible(t, t.window, UiThemeMode::Obsidian, zoom);
        for lang in Language::ALL {
            rust_i18n::set_locale(lang.code());
            t.settle();
            let page = bounds(v, "editor-page");
            let a = bounds(v, left);
            let b = bounds(v, right);
            let space = (b.left() - a.right()).as_f32() * zoom;
            assert!(
                a.left() >= page.left() && b.right() <= page.right(),
                "{lang:?}: {a:?}, {b:?} outside {page:?}"
            );
            assert!(
                (space - expected).abs() <= 1.,
                "{lang:?} at {percent}: {left} to {right} has {space} px"
            );
        }
    }
}

/// A host-sized gap crowds the account name or joins it to the exchange at opposite zooms.
#[test]
fn venue_labels_keep_the_common_gap() {
    run(
        concat!(module_path!(), "::venue_labels_keep_the_common_gap"),
        |t| {
            let mut v = inspector(t, "ExchangeBooks");
            gap(t, &mut v, "editor-venue-0", "editor-venue-core-0", 6.);
        },
    );
}

/// With no tab strip, the fallback buttons must fit together like the other inspector actions.
#[test]
fn hidden_chart_strip_keeps_the_common_action_gap() {
    run(
        concat!(
            module_path!(),
            "::hidden_chart_strip_keeps_the_common_action_gap"
        ),
        |t| {
            let mut v = inspector(t, "ChartTabs");
            gap(t, &mut v, "editor-fallback-add", "editor-fallback-set", 4.);
        },
    );
}

/// The icon and its translated explanation share one row in the common strip even when
/// the preset doubles the workspace pixel size. Losing that budget can clip the retry action.
#[test]
fn refusal_icon_uses_the_strip_zoom() {
    run(
        concat!(module_path!(), "::refusal_icon_uses_the_strip_zoom"),
        |t| {
            let (editor, mut v) = enter(t, [1600., 900.]);
            edit(
                t,
                EditOp::Look(LookSection::new(Some(UiThemeMode::Dark), Some(200))),
            );
            visible(t, t.window, UiThemeMode::Dark, 2.);
            for language in Language::ALL {
                rust_i18n::set_locale(language.code());
                editor.update(&mut t.cx, |e, cx| {
                    e.issue = Some(Issue::Write);
                    cx.notify();
                });
                t.settle();
                let icon = bounds(&mut v, "editor-trouble-icon");
                let text = bounds(&mut v, "editor-trouble-text");
                let retry = bounds(&mut v, "editor-retry");
                let strip = bounds(&mut v, "editor-strip");
                assert_eq!(icon.size, size(px(7.), px(7.)));
                assert!((text.left() - icon.right() - px(3.)).abs() <= px(0.5));
                assert!(text.right() <= retry.left() && retry.right() <= strip.right());
            }
        },
    );
}

/// A wheel during capture moves the destination without moving the pointer. Neither the unscaled
/// row height nor the starting scroll offset identifies the row that will receive the column.
#[test]
fn scrolled_column_lands_on_the_painted_row_at_own_zoom() {
    run(
        concat!(
            module_path!(),
            "::scrolled_column_lands_on_the_painted_row_at_own_zoom"
        ),
        |t| {
            let (editor, mut v) = enter(t, [1800., 606.]);
            edit(
                t,
                EditOp::Look(LookSection::new(Some(UiThemeMode::Dark), Some(200))),
            );
            visible(t, t.window, UiThemeMode::Dark, 2.);
            take_sent_core_commands();
            click(&mut v, "editor-block-Orders", 0.5);
            t.settle();
            let before = editor.read_with(&t.cx, |e, _| e.record.draft.view().blocks.clone());
            reach(&mut v, "editor-grip-0");
            let from = bounds(&mut v, "editor-grip-0");
            let to = bounds(&mut v, "editor-grip-3");
            assert_eq!((to.top() - from.top()) * 2., px(3. * 28.));
            let position = at(&mut v, from.center());
            v.simulate_mouse_move(position, None, Modifiers::none());
            v.simulate_mouse_down(position, LEFT, Modifiers::none());
            v.simulate_event(ScrollWheelEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), (from.top() - to.top()) * 2.)),
                ..Default::default()
            });
            t.settle();
            assert!(bounds(&mut v, "editor-grip-3").contains(&from.center()));
            v.simulate_mouse_up(position, LEFT, Modifiers::none());
            t.settle();
            editor.read_with(&t.cx, |e, _| {
                let entries = &e.record.draft.view().blocks.entries;
                let Some(BlockSettings::Table(table)) = &entries["Orders"].settings else {
                    panic!("reordered table");
                };
                let cols = table.columns.as_ref().expect("column preferences");
                assert_eq!(cols.order[3], "core");
                assert_eq!(&cols.order[..2], ["side", "token"]);
            });
            click(&mut v, "editor-undo", 0.5);
            t.settle();
            assert_eq!(look(t, &editor).scale(), Some(200));
            assert_eq!(
                editor.read_with(&t.cx, |e, _| e.record.draft.view().blocks.clone()),
                before
            );
            assert!(take_sent_core_commands().is_empty());
        },
    );
}

/// Moving from the library to the outer rim must span both existing columns. The
/// clipped chart illustration and the quick action stay in workspace coordinates.
#[test]
fn chart_card_lands_on_the_zoomed_rim_and_its_corner_removes_it() {
    run(
        concat!(
            module_path!(),
            "::chart_card_lands_on_the_zoomed_rim_and_its_corner_removes_it"
        ),
        |t| {
            let (_editor, mut v) = enter(t, [3000., 1600.]);
            edit(
                t,
                EditOp::Look(LookSection::new(Some(UiThemeMode::Dark), Some(200))),
            );
            visible(t, t.window, UiThemeMode::Dark, 2.);
            take_sent_core_commands();
            let scene = bounds(&mut v, "editor-scene");
            let log = bounds(&mut v, "editor-block-Log");
            let card = bounds(&mut v, "editor-card-ChartTabs");
            let from = at(&mut v, card.center());
            let to = at(&mut v, point(log.center().x, scene.bottom() - px(3.)));
            v.simulate_mouse_move(from, None, Modifiers::none());
            v.simulate_mouse_down(from, LEFT, Modifiers::none());
            v.simulate_mouse_move(to, LEFT, Modifiers::none());
            v.simulate_frame();
            let landing = bounds(&mut v, "editor-highlight");
            assert_eq!(landing.size.width, scene.size.width);
            assert_eq!(landing.bottom(), scene.bottom());
            let flyer = bounds(&mut v, "editor-flyer");
            let caption = bounds(&mut v, "editor-chart-caption");
            assert_eq!(caption.size, size(px(240.), px(28.)));
            assert_eq!(caption.left(), flyer.left());
            assert!(caption.bottom() <= flyer.bottom());
            v.simulate_mouse_up(to, LEFT, Modifiers::none());
            t.settle();
            assert_eq!(bounds(&mut v, "editor-block-ChartTabs"), landing);
            let centre = at(&mut v, landing.center());
            v.simulate_mouse_move(centre, None, Modifiers::none());
            t.settle();
            click(&mut v, "editor-quick", 0.8);
            t.settle();
            assert!(v.debug_bounds("editor-block-ChartTabs").is_none());
            assert_eq!(bounds(&mut v, "editor-block-Log"), log);
            assert!(take_sent_core_commands().is_empty());
        },
    );
}
