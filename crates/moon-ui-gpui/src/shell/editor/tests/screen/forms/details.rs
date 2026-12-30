//! Exercise the live inspector, drag labels and counter surfaces in the smallest allowed pane.

use super::*;
use crate::shell::editor::pane::chart::{self, Action};

/// The palette's own Russian chart name must be searchable, independent of the dock tab label.
#[test]
fn chart_card_is_found_by_its_singular_name() {
    run(
        concat!(module_path!(), "::chart_card_is_found_by_its_singular_name"),
        |t| {
            rust_i18n::set_locale("ru");
            attach(t, PresetMode::Manual, copies::row(&[]));
            let mut v = view(t);
            click(&mut v, "editor-search");
            v.simulate_input("График");
            t.settle();
            rect(&mut v, "editor-card-ChartTabs");
            assert!(v.debug_bounds("editor-card-Orders").is_none());
        },
    );
}

/// A disabled last column has a reason even when its label is short enough to fit.
#[test]
fn last_coin_column_is_explained_and_stays_visible() {
    run(
        concat!(
            module_path!(),
            "::last_coin_column_is_explained_and_stays_visible"
        ),
        |t| {
            let ed = attach(t, PresetMode::Manual, copies::row(&["Coins"]));
            let mut v = view(t);
            click(&mut v, "editor-block-Coins");
            t.settle();
            assert!(v.debug_bounds("editor-last-column").is_none());
            for id in ["editor-item-1", "editor-item-2", "editor-item-3"] {
                click(&mut v, id);
                t.settle();
            }
            let row = rect(&mut v, "editor-row-0");
            inside(row, rect(&mut v, "editor-last-column"));
            click(&mut v, "editor-item-0");
            t.settle();
            assert_eq!(columns(t, &ed, "Coins").visible, ["coin"]);
        },
    );
}

/// Alignment under the first field keeps the two actions adjacent even in a wide inspector.
#[test]
fn duplicate_and_remove_share_the_left_edge() {
    run(
        concat!(module_path!(), "::duplicate_and_remove_share_the_left_edge"),
        |t| {
            t.backend
                .update(&mut t.cx, |b, _| b.layout.editor_pane_width = Some(480.));
            attach(t, PresetMode::Manual, copies::row(&["Orders"]));
            let mut v = view(t);
            click(&mut v, "editor-block-Orders");
            t.settle();
            let duplicate = rect(&mut v, "editor-duplicate");
            let remove = rect(&mut v, "editor-remove");
            assert_eq!(duplicate.left(), rect(&mut v, "editor-row-0").left());
            assert_eq!(duplicate.top(), remove.top());
            assert_eq!(remove.left() - duplicate.right(), px(4.));
        },
    );
}

/// The strip's two icon actions operate on tabs, not on the entire chart block.
#[test]
fn chart_buttons_distinguish_adding_and_closing_a_tab() {
    run(
        concat!(
            module_path!(),
            "::chart_buttons_distinguish_adding_and_closing_a_tab"
        ),
        |t| {
            let fields = Sections::from([("chart_tabs".into(), json!(["main", "add"]))]);
            let ed = with_entries(t, PresetMode::Manual, copies::row(&["ChartTabs"]), fields);
            ed.read_with(&t.cx, |e, cx| {
                let room = Bounds::new(point(px(0.), px(0.)), size(px(720.), px(48.)));
                let controls = chart::controls(e, "ChartTabs", room, false, cx);
                let close = controls
                    .iter()
                    .find(|c| matches!(c.action, Action::Close(_)))
                    .unwrap();
                let plus = controls.iter().find(|c| c.action == Action::Menu).unwrap();
                assert_eq!(close.caption(), "Close tab");
                assert_eq!(plus.caption(), "Add a tab");
            });
        },
    );
}

/// A long core still has space of its own between the exchange and the grip at 260 pixels.
#[test]
fn venue_core_and_exchange_keep_separate_columns() {
    run(
        concat!(
            module_path!(),
            "::venue_core_and_exchange_keep_separate_columns"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.layout.editor_pane_width = Some(260.);
                for server in &mut b.config.servers {
                    server.name = "Long core ".repeat(6);
                }
            });
            attach(t, PresetMode::Manual, copies::row(&["ExchangeBooks"]));
            let mut v = view(t);
            click(&mut v, "editor-block-ExchangeBooks");
            t.settle();
            let row = rect(&mut v, "editor-row-0");
            let venue = rect(&mut v, "editor-venue-0");
            let core = rect(&mut v, "editor-venue-core-0");
            let grip = rect(&mut v, "editor-grip-0");
            inside(row, venue);
            inside(row, core);
            assert!(venue.size.width > px(32.) && core.size.width > px(32.));
            assert!(venue.right() < core.left() && core.right() < grip.left());
        },
    );
}

/// The destination size uses a separate numeric face, measured at the regular weight.
#[test]
fn drop_dimensions_fit_beside_the_block_title() {
    run(
        concat!(
            module_path!(),
            "::drop_dimensions_fit_beside_the_block_title"
        ),
        |t| {
            attach(t, PresetMode::Manual, copies::row(&[]));
            let mut v = view(t);
            let from = rect(&mut v, "editor-card-Orders").center();
            let dest = rect(&mut v, "editor-empty").center();
            drag(&mut v, from, dest);
            let landing = rect(&mut v, "editor-highlight");
            let label = rect(&mut v, "editor-drop-label");
            let title = rect(&mut v, "editor-drop-title");
            let numbers = rect(&mut v, "editor-drop-dimensions");
            inside(label, title);
            inside(label, numbers);
            assert!(title.right() < numbers.left());
            let size = format!(
                "{:.0} × {:.0}",
                landing.size.width.as_f32(),
                landing.size.height.as_f32()
            );
            let width = v.update(|_, c| crate::design::mono_body_text_width(c, &size, 400.));
            assert!(numbers.size.width.as_f32() + 1. >= width);
            v.simulate_keystrokes("escape");
            v.simulate_mouse_up(dest, LEFT, Modifiers::none());
        },
    );
}

/// Real counters must stay with their tabs when selection changes without consuming the news.
#[test]
fn scene_tabs_keep_their_own_news_and_core_status_counters() {
    use moon_core::feed::{ConnStatus, FeedMsg, NewsItem, NewsSnapshot};
    run(
        concat!(
            module_path!(),
            "::scene_tabs_keep_their_own_news_and_core_status_counters"
        ),
        |t| {
            t.backend.update(&mut t.cx, |b, _| {
                b.tab_badges.mark_read("News~copy", GROUP, 900);
                let core = b.session.store_mut().core_mut(1).unwrap();
                core.apply(FeedMsg::Status(ConnStatus::Disconnected));
                core.apply(FeedMsg::News(NewsSnapshot {
                    items: vec![NewsItem {
                        id: "n".into(),
                        time_ms: 1200,
                        en: "Update".into(),
                        ..Default::default()
                    }],
                    catalog: Vec::new(),
                }));
            });
            let mut dock = copies::row(&[]);
            dock.center = PresetNode::Tabs {
                panels: vec!["News~copy".into(), "CoreStatus~copy".into()],
                active: Some("CoreStatus~copy".into()),
            };
            attach(t, PresetMode::Manual, dock);
            let mut v = view(t);
            for id in ["editor-tab-News~copy", "editor-tab-CoreStatus~copy"] {
                for (tab, counter) in [
                    ("editor-tab-News~copy", "editor-counter-News~copy"),
                    (
                        "editor-tab-CoreStatus~copy",
                        "editor-counter-CoreStatus~copy",
                    ),
                ] {
                    let badge = rect(&mut v, counter);
                    assert!(badge.size.width > px(0.));
                    inside(rect(&mut v, tab), badge);
                }
                click(&mut v, id);
                t.settle();
            }
            t.backend.update(&mut t.cx, |b, c| {
                assert_eq!(b.tab_badges.watermark("News~copy", GROUP), 900);
                b.tab_badges.set_counters_visible("News", false);
                c.notify();
            });
            t.settle();
            assert!(v.debug_bounds("editor-counter-News~copy").is_none());
        },
    );
}
