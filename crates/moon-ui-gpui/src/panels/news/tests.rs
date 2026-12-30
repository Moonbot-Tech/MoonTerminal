//! Regression tests for News workspace scoping.

/// A later headline on the first core cannot consume an unread headline on another tab.
#[test]
fn reading_one_scope_preserves_the_unread_count_of_another_copy() {
    use super::{BlockCx, NewsView};
    use crate::test_support::fixtures;
    use gpui::{AppContext as _, px, size};
    use moon_core::{
        config::{
            WorkspaceMode,
            presets::sections::blocks::{BlockEntry, BlockSettings, TableBlock, TableCores},
        },
        feed::{FeedMsg, NewsItem, NewsSnapshot},
    };

    const GROUP: &str = "UNIT_01";
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::reading_one_scope_preserves_the_unread_count_of_another_copy"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _en = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend_with_cores(2, cx));
                backend.update(&mut app, |b, _| {
                    // This fixture opens just the panels, so register their window's display scope.
                    b.opening_group_windows.insert(GROUP.into());
                    b.layout
                        .workspace_mode_by_group
                        .insert(GROUP.into(), WorkspaceMode::Classic);
                    for (id, name, time_ms) in [(1, "News", 3000), (2, "News~copy", 2000)] {
                        b.tab_badges.mark_read(name, GROUP, 1000);
                        b.presets
                            .group_mut(GROUP)
                            .live_manual
                            .blocks
                            .entries
                            .insert(
                                name.into(),
                                BlockEntry {
                                    settings: Some(BlockSettings::Table(TableBlock {
                                        cores: TableCores::Uids(vec![id]),
                                        real: None,
                                        filter_row: None,
                                        columns: None,
                                    })),
                                    ..Default::default()
                                },
                            );
                        b.session
                            .store_mut()
                            .core_mut(id)
                            .unwrap()
                            .apply(FeedMsg::News(NewsSnapshot {
                                items: vec![NewsItem {
                                    id: name.into(),
                                    time_ms,
                                    en: "Update".into(),
                                    ..Default::default()
                                }],
                                catalog: Vec::new(),
                            }));
                    }
                });
                let _window = app.open_window(size(px(800.), px(600.)), |w, cx| {
                    let [shown, hidden] = ["News", "News~copy"].map(|name| {
                        let block = BlockCx {
                            name: name.into(),
                            group: GROUP.into(),
                            preview: None,
                        };
                        cx.new(|cx| NewsView::for_block(backend.clone(), block, w, cx))
                    });
                    assert_eq!(shown.read(cx).unread_total, 1);
                    assert_eq!(hidden.read(cx).unread_total, 1);
                    shown.update(cx, |panel, c| panel.mark_read(c));
                    assert_eq!(backend.read(cx).tab_badges.watermark("News", GROUP), 3000);
                    hidden.update(cx, |panel, c| {
                        panel.recount(backend.read(c));
                        assert_eq!(panel.unread_total, 1);
                        panel.mark_read(c);
                        assert_eq!(panel.unread_total, 0);
                    });
                    assert_eq!(
                        backend.read(cx).tab_badges.watermark("News~copy", GROUP),
                        2000
                    );
                    assert_eq!(backend.read(cx).tab_badges.watermark("News", GROUP), 3000);
                    gpui::Empty
                });
            })
        },
    );
}

/// The tags selector must not reappear after leaving a workspace edit.
#[test]
fn lock_dismisses_news_tags() {
    use gpui::AppContext as _;
    crate::test_support::fixtures::edit_popup(
        concat!(module_path!(), "::lock_dismisses_news_tags"),
        |b, w, cx| {
            cx.new(|cx| {
                let mut view = super::NewsView::new(b.clone(), "UNIT_01".into(), w, cx);
                view.tags_open = true;
                view
            })
        },
        |view, _, cx| assert!(!view.read(cx).tags_open),
    );
}

/// Production wiring must treat WorkspaceRevision as authoritative rather than trusting the
/// collision-prone folded news signature, and scope navigation must not mark history fresh.
#[test]
fn workspace_revision_rebuilds_news_scope_without_fresh_history() {
    let src = include_str!("mod.rs");
    let observer = src
        .split("let workspace_revision = backend.read(cx).workspace_revision();")
        .nth(1)
        .and_then(|tail| tail.split(".detach();").next())
        .expect("workspace observer must exist");
    assert!(observer.contains("this.rebuild_workspace_scope(b);"));
    assert!(!observer.contains("cache_sig != Some(sig)"));

    let rebuild = src
        .split("fn rebuild_workspace_scope(")
        .nth(1)
        .and_then(|tail| tail.split("\n    }").next())
        .expect("authoritative scope rebuild must exist");
    assert!(rebuild.contains("self.cached = Rc::new(self.collect(b));"));
    assert!(rebuild.contains("self.catalog = self.collect_catalog(b);"));
    assert!(rebuild.contains("self.flash.clear();"));
    assert!(!rebuild.contains("fresh"));
}

/// Cards and chart marks share tag_color: custom RGB must survive both theme changes and persisted
/// settings reloads, while legacy symbolic keys continue to follow the selected theme.
#[test]
fn saved_custom_tag_color_is_fixed_while_symbolic_color_follows_theme() {
    let settings: moon_core::config::NewsTagSettings = serde_json::from_str(
        r##"{"colors":{"custom":"#12aBcD","legacy":"red","unknown":"future-key"}}"##,
    )
    .expect("valid persisted tag colors");
    for config in [
        moon_ui::MoonThemeConfig::moon_terminal(),
        moon_ui::MoonThemeConfig::moon_light(),
    ] {
        let palette = moon_ui::MoonTheme::from_config(config).palette;
        assert_eq!(
            super::tag_color("CUSTOM", &settings, palette),
            Some(0x12abcd)
        );
        assert_eq!(
            super::tag_color("legacy", &settings, palette),
            Some(palette.red)
        );
        assert_eq!(super::tag_color("unknown", &settings, palette), None);
        assert_eq!(super::tag_color("neutral", &settings, palette), None);
    }
}

/// A non-tabular feed cannot export arbitrary keys masquerading as columns.
#[test]
fn a_feed_has_no_exportable_column_names() {
    use moon_core::config::presets::SectionCodec;
    use moon_core::config::presets::sections::blocks::BLOCKS;
    let mut value = serde_json::json!({"entries":{"News~ab12":{"settings":{
        "kind":"table","cores":"all","columns":{"visible":["private"],"order":["private"]}
    }}}});
    BLOCKS.sanitize(&mut value);
    assert!(!value.to_string().contains("private"));
}

/// A copy keeps its own read mark even when the background sibling has the same feed.
#[test]
fn reading_a_copy_keeps_its_siblings_badge() {
    use crate::test_support::fixtures;
    use gpui::{AppContext, px, size};
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::reading_a_copy_keeps_its_siblings_badge"),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut app = fixtures::visual_app();
                app.update(moon_ui::init);
                let backend = app.update(|cx| fixtures::backend(Vec::new(), cx));
                let mut first = None;
                app.open_window(size(px(800.), px(480.)), |window, cx| {
                    let mut build = |name: &str, cx: &mut gpui::App| {
                        cx.new(|cx| {
                            let mut view =
                                super::NewsView::new(backend.clone(), "A".into(), window, cx);
                            view.set_block(
                                super::BlockCx {
                                    preview: None,
                                    group: "A".into(),
                                    name: name.into(),
                                },
                                cx,
                            );
                            view.cached = std::rc::Rc::new(vec![moon_core::feed::NewsItem {
                                time_ms: 1234,
                                ..Default::default()
                            }]);
                            view.recount(backend.read(cx));
                            view
                        })
                    };
                    let a = build("News", cx);
                    let b = build("News~ab12", cx);
                    assert_eq!((a.read(cx).unread_total, b.read(cx).unread_total), (1, 1));
                    b.update(cx, |panel, cx| panel.mark_read(cx));
                    assert_eq!(b.read(cx).unread_total, 0);
                    first = Some(a);
                    assert_eq!(
                        backend.read(cx).tab_badges.watermark("News~ab12", "A"),
                        1234
                    );
                    assert_eq!(backend.read(cx).tab_badges.watermark("News", "A"), 0);
                    moon_ui::Root::new(b, window, cx)
                });
                let first = first.expect("the first copy");
                app.update(|cx| assert_eq!(first.read(cx).unread_total, 1));
            });
        },
    );
}
