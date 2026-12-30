//! Contrast and colour roles on the common-scale appearance page.

use super::{THEMES, card_ink, card_palette, selector_palette, title_marks};
use crate::{contrast::contrast_ratio, design::u32_to_rgb};

/// Inherited captions must remain readable on their actual MoonSelectableCard background.
#[test]
fn inherited_card_names_clear_the_body_contrast_floor() {
    for mode in THEMES {
        let p = card_palette(mode);
        let ink = card_ink(p, false);
        assert!(
            contrast_ratio(u32_to_rgb(ink), u32_to_rgb(p.panel_high)) >= 4.5,
            "{mode:?}"
        );
        assert_ne!(ink, card_ink(p, true));
    }
}

/// The filled segment uses a neutral raised surface and legible ink on both choices.
#[test]
fn appearance_selectors_use_neutral_readable_choices() {
    for mode in THEMES {
        let p = card_palette(mode);
        let source = selector_palette(p);
        assert_eq!(source.amber, p.panel_high);
        assert_ne!(source.amber, p.chrome);
        for (ink, background) in [
            (source.text_muted, p.chrome),
            (source.on_accent, source.amber),
        ] {
            assert!(
                contrast_ratio(u32_to_rgb(ink), u32_to_rgb(background)) >= 4.5,
                "{mode:?}"
            );
        }
    }
}

/// Two faded marks would erase the distinction between blue and amber title bars.
#[test]
fn theme_previews_show_their_own_accent() {
    for mode in THEMES {
        let p = card_palette(mode);
        let [first, second] = title_marks(p);
        assert_eq!(first, p.accent);
        assert_ne!(first, second);
    }
}
