//! Drive the real card and inspector controls with a private profile and no trading session.

use super::matrix::reach;
use super::*;
use moon_core::config::{
    KeySlot,
    presets::{
        actions::{ButtonAction, WindowAction},
        library::{
            Button, ButtonColor, ButtonIcon, CoinPeriod, Figure, LibraryId, OwnBlock, ReportMetric,
            Tile, TilePeriod,
        },
        sections::blocks::TableCores,
    },
};
use moon_core::session::take_sent_core_commands;

mod library;

/// Resolve what the scene sees, independently of the inspector's own text state.
fn placed(t: &Terminal, ed: &Entity<Editor>, name: &str) -> (LibraryId, OwnBlock) {
    ed.read_with(&t.cx, |editor, cx| {
        let draft = &editor.record.draft;
        let key = draft.view().blocks.entries[name].library_id().unwrap();
        (
            key,
            draft
                .own(&editor.backend.read(cx).presets.library, key)
                .unwrap()
                .clone(),
        )
    })
}

/// The platform's minimum 1094 by 606 becomes 547 by 303 in content pixels.
fn minimum(t: &mut Terminal, v: &mut VisualTestContext) {
    t.backend
        .update(&mut t.cx, |b, _| b.layout.editor_pane_width = Some(260.));
    v.simulate_resize(size(px(1094.), px(606.)));
    v.update(|w, app| {
        moon_ui::MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 2.),
            app,
        );
        w.set_content_zoom(2., app);
    });
    t.settle();
    assert_eq!(v.update(|w, _| w.viewport_size()), size(px(547.), px(303.)));
}

/// A long list must be scrollable all the way to its last real control.
pub(super) fn press(v: &mut VisualTestContext, id: &'static str) {
    let area = rect(v, "editor-page");
    if id.starts_with("editor-action-") {
        action_row(v, area, id);
    } else {
        reach(v, area, id);
    }
    click(v, id);
}

/// Bring the nested menu into the inspector, then scroll only the menu to its row.
fn action_row(v: &mut VisualTestContext, page: Bounds<Pixels>, id: &'static str) {
    let list = rect(v, "editor-actions");
    if page.intersect(&list) != list {
        super::matrix::scroll(
            v,
            gpui::point(page.left() + px(4.), page.center().y),
            (list.center().y - page.center().y).as_f32(),
        );
    }
    let list = rect(v, "editor-actions");
    inside(page, list);
    reach(v, list, id);
    assert_eq!(rect(v, "editor-actions"), list, "inspector moved at {id}");
    inside(page, rect(v, id));
}

/// Keep paired cards in the same row without covering a neighbour or its delete target.
fn pair(v: &mut VisualTestContext, first: &'static str, second: &'static str) {
    let area = rect(v, "editor-page");
    reach(v, area, first);
    separate(v, area, &[first, second]);
    assert!(rect(v, first).right() < rect(v, second).left());
    assert_eq!(rect(v, first).top(), rect(v, second).top());
}

/// Check the actual font and text run against the painted bounds, including fallback scripts.
fn shaped(v: &mut VisualTestContext, text: &str, bounds: Bounds<Pixels>, weight: gpui::FontWeight) {
    v.update(|w, cx| {
        let run = gpui::TextRun {
            len: text.len(),
            font: gpui::Font {
                weight,
                ..gpui::font(crate::design::ui_font())
            },
            ..Default::default()
        };
        let line = w.text_system().shape_line(
            text.to_owned().into(),
            crate::design::t_caption(cx),
            &[run],
            None,
        );
        assert!(
            line.width() <= bounds.size.width + px(1.)
                && line.ascent + line.descent <= bounds.size.height + px(1.),
            "{text:?} shaped to {:?} × {:?} in {bounds:?}",
            line.width(),
            line.ascent + line.descent
        );
    });
}

/// Empty, disabled, assigned, active and named buttons share the same pane at every locale.
#[test]
fn own_cards_and_button_fields_fit_the_minimum_window() {
    run(
        concat!(
            module_path!(),
            "::own_cards_and_button_fields_fit_the_minimum_window"
        ),
        |t| {
            let mut v = view(t);
            minimum(t, &mut v);
            let ed = attach(t, PresetMode::Manual, copies::row(&[]));
            let blank = ed.read_with(&t.cx, |e, _| e.record.clone());
            let long = "W".repeat(64);
            let original = OwnBlock::Button(Button {
                label: Some(long.clone()),
                icon: Some(ButtonIcon::TrendingUp),
                color: ButtonColor::Blue,
                action: Some(ButtonAction::Window(WindowAction::Analytics)),
            });
            let mut library = moon_core::config::presets::library::Library::default();
            library.add(original.clone()).unwrap();
            library
                .add(OwnBlock::Tile(Tile {
                    figure: Figure::ConnectedCores,
                    ..Default::default()
                }))
                .unwrap();
            t.backend.update(&mut t.cx, |b, cx| {
                // Select the slot exercised below independently of the profile's default size.
                b.set_order_size_sel(GROUP, 0);
                assert_eq!(b.write_aligned_order_sizes(GROUP).1, 0);
                b.presets.library = library.into();
                cx.notify();
            });
            for lang in Language::ALL {
                rust_i18n::set_locale(lang.code());
                ed.update(&mut t.cx, |e, cx| {
                    // The preceding language's redo branch still reserves its placement name.
                    // Start each measurement from the same empty draft and canonical selectors.
                    e.record.clone_from(&blank);
                    e.select(None, cx);
                    cx.notify();
                });
                t.settle();
                pair(&mut v, "editor-card-Tile", "editor-card-Button");
                let page = rect(&mut v, "editor-page");
                reach(&mut v, page, "editor-own-delete-0");
                separate(
                    &mut v,
                    page,
                    &["editor-own-delete-0", "editor-own-delete-1"],
                );
                let left = rect(&mut v, "editor-own-card-0");
                let right = rect(&mut v, "editor-own-card-1");
                assert!(
                    left.right() < right.left() && left.top() == right.top(),
                    "{left:?} {right:?}"
                );
                inside(left, rect(&mut v, "editor-own-delete-0"));
                inside(right, rect(&mut v, "editor-own-delete-1"));
                let lines = v.update(|_, cx| {
                    let available = left.size.width.as_f32() - 16.;
                    let lines = crate::panels::instance::own::caption::lines(&long, available, cx);
                    assert_eq!(lines.iter().map(|s| &**s).collect::<String>(), long);
                    for line in &lines {
                        assert!(crate::design::ui_caption_text_width(cx, line, 500.) <= available);
                    }
                    assert!(
                        left.size.height
                            >= (crate::design::t_caption(cx) + px(3.)) * lines.len() as f32
                    );
                    lines
                });
                let first = rect(&mut v, "own-button-lines-0-0");
                inside(left, first);
                for line in &lines {
                    shaped(&mut v, line, first, gpui::FontWeight::MEDIUM);
                }
                press(&mut v, "editor-card-Button");
                t.settle();
                assert_eq!(
                    ed.read_with(&t.cx, |e, _| e.selected.clone()).as_deref(),
                    Some("Button"),
                    "{lang:?}"
                );
                let page = rect(&mut v, "editor-page");
                separate(&mut v, page, &["editor-back", "editor-button-preview"]);
                inside(
                    rect(&mut v, "editor-scene"),
                    rect(&mut v, "editor-preview-Button"),
                );
                assert!(v.debug_bounds("own-button-empty").is_some());
                assert!(v.debug_bounds("editor-own-usage").is_none());
                action_row(&mut v, page, "editor-action-0");
                action_row(&mut v, page, "editor-action-38");
                press(&mut v, "editor-action-0");
                t.settle();
                assert!(v.debug_bounds("editor-action-0").is_none());
                assert!(v.debug_bounds("own-button-disabled").is_some());
                let (id, _) = placed(t, &ed, "Button");
                for target in [
                    "editor-field-action",
                    "editor-field-own-caption",
                    "editor-icon-11",
                    "editor-color-4",
                    "editor-own-usage",
                    "editor-duplicate",
                    "editor-remove",
                ] {
                    reach(&mut v, page, target);
                }
                let usage = rect(&mut v, "editor-own-usage");
                shaped(
                    &mut v,
                    &rust_i18n::t!("editor.only_here"),
                    usage,
                    gpui::FontWeight::NORMAL,
                );
                ed.update(&mut t.cx, |e, cx| e.change_own(id, original.clone(), cx));
                t.settle();
                reach(&mut v, page, "editor-button-preview");
                assert!(v.debug_bounds("own-button-pressed").is_none());
                let want = OwnBlock::Button(Button {
                    label: Some(long.clone()),
                    action: Some(ButtonAction::Key(KeySlot::OrderSize(0))),
                    ..Default::default()
                });
                ed.update(&mut t.cx, |e, cx| e.change_own(id, want, cx));
                t.settle();
                assert!(v.debug_bounds("own-button-pressed").is_some());
                assert_eq!(placed(t, &ed, "Button").1.kind(), BlockKind::Button);
                // Undo the three definition edits and the provisional placement together with its row.
                ed.update(&mut t.cx, |e, cx| {
                    for _ in 0..4 {
                        e.undo(cx);
                    }
                });
                t.settle();
                assert!(ed.read_with(&t.cx, |e, _| {
                    e.record.draft.view().dock.panel_names().is_empty()
                }));
            }
        },
    );
}

/// Touch each source and its controls in the actual 200% zoomed editor, including a bad pin.
#[test]
fn all_tile_figures_rebind_in_each_language_without_changing_their_placement() {
    run(
        concat!(
            module_path!(),
            "::all_tile_figures_rebind_in_each_language_without_changing_their_placement"
        ),
        |t| {
            let mut v = view(t);
            minimum(t, &mut v);
            let ed = attach(t, PresetMode::Manual, copies::row(&[]));
            ed.update(&mut t.cx, |e, cx| e.place(EditOp::Add(BlockKind::Tile), cx));
            t.backend.update(&mut t.cx, |b, c| {
                *b.session.store_mut() = fixtures::core_store(3, 0, 0, 0, 0);
                for id in 1..=3 {
                    let wallet = &mut b.session.store_mut().core_mut(id).unwrap().assets.global;
                    wallet.usd_rate_known = true;
                    wallet.free_usdt = 12345678901234.5;
                    wallet.total_usdt = 12345678901236.5;
                }
                b.session
                    .store_mut()
                    .core_mut(3)
                    .unwrap()
                    .apply(moon_core::feed::FeedMsg::Status(
                        moon_core::feed::ConnStatus::Disconnected,
                    ));
                c.notify();
            });
            t.settle();
            let (id, _) = placed(t, &ed, "Tile");
            let report = |metric| Figure::Report {
                metric,
                period: TilePeriod::Days7,
            };
            for lang in Language::ALL {
                rust_i18n::set_locale(lang.code());
                for figure in [
                    report(ReportMetric::Profit),
                    report(ReportMetric::Deals),
                    report(ReportMetric::WinRate),
                    report(ReportMetric::ProfitFactor),
                    report(ReportMetric::AverageOrder),
                    Figure::FreeBalance,
                    Figure::TotalBalance,
                    Figure::OpenOrders,
                    Figure::OpenPnl,
                    Figure::CoinChange {
                        coin: "XALPHAUSDT".into(),
                        period: CoinPeriod::Hours24,
                    },
                    Figure::ConnectedCores,
                    Figure::ExchangePing,
                ] {
                    let next = OwnBlock::Tile(Tile {
                        title: Some("W".repeat(64)),
                        figure: figure.clone(),
                        cores: match figure {
                            Figure::FreeBalance => TableCores::Uids(vec![1]),
                            Figure::TotalBalance | Figure::ConnectedCores => TableCores::All,
                            _ => TableCores::Uids(vec![999]),
                        },
                        ..Default::default()
                    });
                    ed.update(&mut t.cx, |e, cx| e.change_own(id, next.clone(), cx));
                    t.settle();
                    assert_eq!(placed(t, &ed, "Tile"), (id, next));
                    let panel = rect(&mut v, "editor-preview-Tile");
                    inside(rect(&mut v, "editor-scene"), panel);
                    let page = rect(&mut v, "editor-page");
                    reach(&mut v, page, "editor-tile-preview");
                    separate(&mut v, page, &["editor-back", "editor-tile-preview"]);
                    for target in [
                        "editor-field-own-caption",
                        "editor-field-figure",
                        "editor-field-cores",
                    ] {
                        reach(&mut v, page, target);
                    }
                    if matches!(figure, Figure::Report { .. }) {
                        reach(&mut v, page, "editor-field-tile-period");
                    }
                    if matches!(figure, Figure::CoinChange { .. }) {
                        reach(&mut v, page, "editor-field-coin");
                        reach(&mut v, page, "editor-field-interval");
                    }
                    if matches!(
                        figure,
                        Figure::Report { .. } | Figure::CoinChange { .. } | Figure::OpenPnl
                    ) {
                        reach(&mut v, page, "editor-field-tile-view");
                    } else {
                        assert!(v.debug_bounds("editor-field-tile-view").is_none());
                    }
                    reach(&mut v, page, "editor-own-usage");
                    let usage = rect(&mut v, "editor-own-usage");
                    shaped(
                        &mut v,
                        &rust_i18n::t!("editor.only_here"),
                        usage,
                        gpui::FontWeight::NORMAL,
                    );
                }
            }
        },
    );
}

/// A blank placement offers actions immediately, without advertising an inert library card.
#[test]
fn removing_an_unassigned_button_leaves_no_library_card() {
    run(
        concat!(
            module_path!(),
            "::removing_an_unassigned_button_leaves_no_library_card"
        ),
        |t| {
            let mut v = view(t);
            let ed = attach(t, PresetMode::Manual, copies::row(&[]));
            press(&mut v, "editor-card-Button");
            t.settle();
            assert!(v.debug_bounds("editor-action-0").is_some());
            assert!(v.debug_bounds("editor-own-usage").is_none());
            press(&mut v, "editor-remove");
            t.settle();
            assert!(v.debug_bounds("editor-card-Button").is_some());
            assert!(v.debug_bounds("editor-own-card-0").is_none());
            assert!(v.debug_bounds("editor-own-delete-0").is_none());
            ed.read_with(&t.cx, |e, cx| {
                let live = &e.backend.read(cx).presets.library;
                assert_eq!(&e.record.draft.library(live).unwrap(), live.as_ref());
            });
        },
    );
}

/// A linked place and the independent duplicate must react differently to a shared edit.
#[test]
fn editing_button_cards_never_dispatches_and_only_the_library_cross_deletes_everywhere() {
    run(
        concat!(
            module_path!(),
            "::editing_button_cards_never_dispatches_and_only_the_library_cross_deletes_everywhere"
        ),
        |t| {
            let mut v = view(t);
            let ed = attach(t, PresetMode::Manual, copies::row(&[]));
            take_sent_core_commands();
            press(&mut v, "editor-card-Button");
            t.settle();
            press(&mut v, "editor-action-11");
            t.settle();
            press(&mut v, "editor-field-own-caption");
            v.simulate_input("Choice");
            t.settle();
            press(&mut v, "editor-icon-1");
            press(&mut v, "editor-color-2");
            t.settle();
            let (id, block) = placed(t, &ed, "Button");
            assert_eq!(
                block,
                OwnBlock::Button(Button {
                    action: Some(ButtonAction::Key(KeySlot::OrderSize(0))),
                    label: Some("Choice".into()),
                    icon: Some(ButtonIcon::ArrowUp),
                    color: ButtonColor::Green,
                })
            );
            press(&mut v, "editor-button-preview");
            click(&mut v, "editor-preview-Button");
            t.settle();
            press(&mut v, "editor-back");
            t.settle();
            press(&mut v, "editor-own-card-0");
            t.settle();
            let other = ed.read_with(&t.cx, |e, _| e.selected.clone().unwrap());
            assert_ne!(other, "Button");
            assert_eq!(placed(t, &ed, &other).0, id);
            press(&mut v, "editor-duplicate");
            t.settle();
            let copy = ed.read_with(&t.cx, |e, _| e.selected.clone().unwrap());
            let (fork, independent) = placed(t, &ed, &copy);
            assert_ne!(fork, id);
            assert_eq!(independent, block);
            press(&mut v, "editor-remove");
            t.settle();
            assert_eq!(placed(t, &ed, &other).0, id);
            press(&mut v, "editor-own-delete-0");
            t.settle();
            assert!(ed.read_with(&t.cx, |e, cx| {
                let draft = &e.record.draft;
                let live = &e.backend.read(cx).presets.library;
                draft.view().dock.panel_names().is_empty()
                    && draft.own(live, id).is_none()
                    && draft.own(live, fork).is_some()
            }));
            ed.update(&mut t.cx, |e, cx| e.undo(cx));
            t.settle();
            assert_eq!(placed(t, &ed, "Button"), (id, block.clone()));
            assert_eq!(placed(t, &ed, &other), (id, block));
            assert!(take_sent_core_commands().is_empty());
            assert!(
                t.backend
                    .read_with(&t.cx, |b, _| b.presets.library.entries().next().is_none())
            );
        },
    );
}
