use super::{HotkeysConfig, KeySlot, PullDiff};
use moon_core::feed::{ConnStatus, FeedMsg};
use moon_core::session::store::CoreData;

#[test]
fn preview_needs_a_full_layout_since_reconnection() {
    let _locale = crate::test_locale::force("en");
    let draft = HotkeysConfig::default();
    let mut data = CoreData::new();
    let layout = |key: u8, from_full_snapshot| {
        let mut config = moon_core_settings::core_config_from_proto(&Default::default());
        config.manual.core_hotkeys.order_size[0] = u16::from(key);
        FeedMsg::CoreConfig {
            config,
            from_full_snapshot,
        }
    };
    let preview = |data: &CoreData| {
        PullDiff::current(data, &draft).and_then(|diff| {
            diff.keys
                .into_iter()
                .find(|r| r.slot == KeySlot::OrderSize(0))?
                .new_key
        })
    };
    data.apply(FeedMsg::Status(ConnStatus::Ready));
    data.apply(layout(b'Q', true));
    assert_eq!(preview(&data).as_deref(), Some("q"));
    data.apply(FeedMsg::Status(ConnStatus::Disconnected));
    assert!(preview(&data).is_none());
    data.apply(FeedMsg::Status(ConnStatus::Ready));
    data.apply(layout(b'Q', false));
    assert!(preview(&data).is_none());
    data.apply(layout(b'W', true));
    assert_eq!(preview(&data).as_deref(), Some("w"));
}
