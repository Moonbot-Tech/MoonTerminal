//! Regression tests for News workspace scoping.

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

/// A copy must advance the bare News watermark for both badges, including a sibling kept in the background.
#[test]
fn reading_one_copy_clears_both_badges() {
    use crate::test_support::fixtures;
    use gpui::{AppContext, px, size};
    fixtures::in_own_data_dir(
        concat!(module_path!(), "::reading_one_copy_clears_both_badges"),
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
                    assert_eq!(backend.read(cx).tab_badges.watermark("News", "A"), 1234);
                    moon_ui::Root::new(b, window, cx)
                });
                let first = first.expect("the first copy");
                app.update(|cx| assert_eq!(first.read(cx).unread_total, 0));
            });
        },
    );
}
