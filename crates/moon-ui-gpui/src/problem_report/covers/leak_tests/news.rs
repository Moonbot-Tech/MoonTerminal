//! Market news contains no private owner data.

/// A public headline must still be painted by the merged feed.
pub(super) fn seed(core: &mut moon_core::session::store::CoreData) {
    core.news.items.push(moon_core::feed::NewsItem {
        id: "1".into(),
        time_ms: 1_700_000_000_000,
        en: "XALPHA bulletin".into(),
        coins: vec!["XALPHA".into()],
        no_translate: true,
        ..Default::default()
    });
    core.news_rev += 1;
}
