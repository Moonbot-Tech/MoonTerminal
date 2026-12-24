use super::{Badge, badge_kind, kinds_text};

fn badge(kind: u8, is_short: bool, trades: usize) -> Badge {
    Badge {
        kind,
        is_short,
        trades,
    }
}

/// The closed filter by kind stays as wide as one name, and names the kind as the table of
/// strategies does.
#[test]
fn the_kind_filter_says_the_first_name_and_how_many_more() {
    let text = |kinds: &[u8]| kinds_text(&kinds.iter().copied().collect());
    assert_eq!(text(&[]), None);
    assert_eq!(text(&[6]).as_deref(), Some("MoonShot"));
    assert_eq!(text(&[20, 6, 18]).as_deref(), Some("MoonShot +2"));
}

/// Two badges of one kind are of its two sides, and the tooltip tells them apart.
///
/// Mutation: name the kind alone, and it stands there twice.
#[test]
fn a_badge_in_words_names_its_side_beside_the_other_one() {
    let fired = [badge(6, false, 12), badge(20, false, 1), badge(20, true, 2)];
    let words: Vec<String> = fired.iter().map(|one| badge_kind(one, &fired)).collect();
    assert_eq!(words, ["12×MoonShot", "MoonHook LONG", "2×MoonHook SHORT"]);
}
