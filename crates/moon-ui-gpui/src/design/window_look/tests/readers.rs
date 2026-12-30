//! The saved mini charts and the two live chart samples use different sources during Settings.

use gpui::{AppContext as _, px, size};
use moon_core::config::{ChartTheme, UiThemeMode};
use moon_ui::{MoonPalette, MoonTheme, MoonThemeConfig, Root};

use super::{OWNER, PEER, choose, setup, workspace};
use crate::panels::{BtcMiniPanel, DetectsPanel, registry::DetachedContent};
use crate::test_support::fixtures;
use crate::window::detached::DetachedWindow;

/// Make the requested price line legible without any contrast correction by the ladder.
fn sample(theme: &mut ChartTheme, ink: [u8; 3], ground: u8) {
    theme.candle_up = ink;
    theme.price_line = ink;
    theme.book_bg = [ground; 3];
    theme.book_bg_bid = [ground; 3];
    theme.book_bg_ask = [ground; 3];
    theme.book_level_alpha = 0.;
}

/// A chosen theme suppresses the draft even for samples. A scale on its own must
/// leave the same distinction between saved mini charts and previews as a plain peer.
#[test]
fn workspace_look_resolves_mini_charts_ladder_and_figure_samples() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_resolves_mini_charts_ladder_and_figure_samples"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                let backend = setup(&mut app);
                let owner = workspace(&mut app, &backend, OWNER);
                let peer = workspace(&mut app, &backend, PEER);
                let saved = [1, 2, 3];
                let draft = [23, 24, 25];
                let own = [230, 231, 232];
                backend.update(&mut app, |b, cx| {
                    sample(&mut b.config.theme.light, saved, 255);
                    sample(&mut b.config.theme.obsidian, own, 0);
                    let mut preview = b.config.clone();
                    sample(&mut preview.theme.light, draft, 255);
                    sample(&mut preview.theme.obsidian, [212, 213, 214], 0);
                    b.preview = Some(preview);
                    cx.notify();
                });
                for (host, group, choice, scale, mini, live, zoom) in [
                    (
                        owner,
                        OWNER,
                        Some(UiThemeMode::Obsidian),
                        Some(2.),
                        own,
                        own,
                        2.,
                    ),
                    (
                        peer,
                        PEER,
                        Some(UiThemeMode::Obsidian),
                        Some(2.),
                        saved,
                        draft,
                        1.,
                    ),
                    (owner, OWNER, None, Some(2.), saved, draft, 2.),
                    (owner, OWNER, None, None, saved, draft, 1.),
                ] {
                    choose(&mut app, &backend, choice, scale);
                    super::appearance(&app, host);
                    host.update(&mut app, |_, window, cx| {
                        let btc = cx
                            .new(|cx| BtcMiniPanel::new(backend.clone(), group.into(), window, cx));
                        let cards = cx.new(|cx| {
                            DetectsPanel::new(
                                backend.clone(),
                                group.into(),
                                window.window_handle(),
                                cx,
                            )
                        });
                        let b = backend.read(cx);
                        assert_eq!(
                            btc.read(cx).line_color(b, true, window),
                            crate::design::rgb_to_u32(mini)
                        );
                        assert_eq!(cards.read(cx).card_theme(b, window).candle_up, mini);
                        assert_eq!(b.workspace_ladder_highlight(group), live);
                        assert_eq!(b.chart_appearance_in(window).chart_theme().candle_up, live);
                        assert_eq!(window.content_zoom(), zoom);
                    })
                    .unwrap();
                }
                app.quit();
            })
        },
    );
}

/// A detached panel may cache values while being constructed, before the first frame.
#[test]
fn workspace_look_is_installed_before_detached_panel_construction() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::workspace_look_is_installed_before_detached_panel_construction"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let mut app = fixtures::visual_app();
                let backend = setup(&mut app);
                choose(&mut app, &backend, Some(UiThemeMode::Obsidian), Some(2.));
                let palette = MoonTheme::from_config(MoonThemeConfig::moon_obsidian()).palette;
                app.open_window(size(px(1600.), px(1000.)), |window, cx| {
                    let view = cx.new(|cx| {
                        DetachedWindow::new(
                            backend.clone(),
                            OWNER.into(),
                            "Orders".into(),
                            |_, cx| {
                                assert_eq!(MoonPalette::active(cx), palette);
                                assert_eq!(MoonTheme::content_zoom(cx), 2.);
                                DetachedContent {
                                    view: cx.new(|_| gpui::Empty).into(),
                                    widths_reset: None,
                                }
                            },
                            window,
                            cx,
                        )
                    });
                    Root::new(view, window, cx)
                });
                app.quit();
            })
        },
    );
}
