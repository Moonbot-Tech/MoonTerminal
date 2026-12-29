//! Mount the actual tool root and select its page before the first capture.

use super::{level::LevelView, view::ScreenerView, window::ScreenerWindow};
use gpui::{AnyView, App, AppContext, Entity, Window};

/// Each variant changes the source of a caption or the visibility of an account value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Scene {
    Single,
    PerCore,
    Grouped,
    Filtered,
    DifferentFloors,
    NoSessions,
    NoPublication,
    Hidden,
    Away,
    Preparing,
    Collecting,
    LowVolume,
    LowVenueVolume,
    Levels,
    Scanning,
    NoExchanges,
    NoMatches,
    NoHistory,
    NoEvent,
    NoPickingRows,
    NoSqueeze,
    NoBreakout,
}

/// Register the actual singleton handle before asking the production root to stamp a frame.
pub(crate) fn window(
    scene: Scene,
    suffix: char,
    backend: Entity<crate::Backend>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let levels = matches!(
        scene,
        Scene::Levels
            | Scene::Scanning
            | Scene::NoExchanges
            | Scene::NoMatches
            | Scene::NoHistory
            | Scene::NoEvent
            | Scene::NoPickingRows
            | Scene::NoSqueeze
            | Scene::NoBreakout
    );
    backend.update(cx, |b, _| {
        b.screener_window = Some(window.window_handle().downcast().unwrap());
        b.layout.tour.get_or_insert_default().screener_seen = true;
        b.layout.screener_tab = Some(if levels { "level" } else { "coin" }.into());
        let coins = b.layout.screener_coins.get_or_insert_default();
        coins.preview = Some(scene != Scene::Single);
        coins.four = Some(scene == Scene::Grouped);
        coins.news = Some(scene != Scene::Single);
    });
    let host = cx.new(|cx| ScreenerWindow::new(backend, window, cx));
    let page = host.read(cx).deck.page().view.clone();
    if levels {
        page.downcast::<LevelView>()
            .unwrap_or_else(|_| panic!("Levels tab"))
            .update(cx, |view, cx| view.seed_levels(scene, suffix, cx));
    } else {
        page.downcast::<ScreenerView>()
            .unwrap_or_else(|_| panic!("Coin tab"))
            .update(cx, |view, cx| view.seed_coins(scene, suffix, cx));
    }
    host.into()
}

/// Open the real gear popup to check that the layer observer sees it.
pub(crate) fn settings(
    backend: Entity<crate::Backend>,
    host: &mut Window,
    cx: &mut App,
) -> AnyView {
    let view = window(Scene::Single, 'A', backend, host, cx);
    view.clone()
        .downcast::<ScreenerWindow>()
        .unwrap_or_else(|_| panic!("Screener root"))
        .update(cx, |this, cx| this.show_settings(true, cx));
    view
}
