//! Counted notices for the import, export, inspector and figure paths.

use crate::test_locale;
use rust_i18n::t;

/// A title is optional. The notice counts definitions even when none has a caption.
#[test]
fn import_describes_all_custom_definitions_without_claiming_captions() {
    test_locale::warm();
    for (lang, words) in [
        ("en", "Custom blocks"),
        ("es", "Bloques propios"),
        ("pt", "Blocos personalizados"),
        ("ru", "Своих блоков"),
        ("uk", "Власних блоків"),
        ("tr", "Özel blok"),
        ("vi", "Khối riêng"),
        ("zh", "自定义区块"),
    ] {
        let _locale = test_locale::force(lang);
        assert_eq!(
            t!("editor.import_own", count = 2).as_ref(),
            format!("{words} · 2")
        );
    }
}

/// A count label must handle one placement and one reusable definition independently.
#[test]
fn one_custom_placement_has_no_plural_suffix_on_the_number() {
    test_locale::warm();
    for (lang, blocks, own, buttons) in [
        ("en", "Blocks", "Custom", "Buttons"),
        ("es", "Bloques", "Propios", "Botones"),
        ("pt", "Blocos", "Personalizados", "Botões"),
    ] {
        let _locale = test_locale::force(lang);
        for n in [1, 3] {
            let notice = |own| {
                crate::shell::lite_popup::presets::export_line(
                    "A",
                    moon_core::config::presets::library::Transfer {
                        blocks: n,
                        windows: 1,
                        buttons: 5,
                        own,
                    },
                )
            };
            let text = notice(1);
            for line in [&text, &notice(0)] {
                assert!(line.contains(&format!("{buttons} 5")), "{line}");
                assert!(!line.contains("%{"));
                if lang == "en" {
                    assert!(line.contains("1 window"), "{line}");
                }
            }
            assert!(!notice(0).contains(own));
            assert!(text.contains(&format!("{blocks} {n} · {own} 1")), "{text}");
        }
    }
}

/// One missing spend must not manufacture a plural English order.
#[test]
fn one_excluded_spend_uses_a_count_label() {
    test_locale::warm();
    let _locale = test_locale::force("en");
    assert_eq!(
        t!("editor.tile.skipped", n = 1).as_ref(),
        "Orders excluded · 1"
    );
}

/// Russian and Ukrainian both change case again at 21. A separate count works for all.
#[test]
fn shared_notices_keep_slavic_counts_outside_case_endings() {
    test_locale::warm();
    for lang in ["ru", "uk"] {
        let _locale = test_locale::force(lang);
        for count in [2, 5, 21, 31] {
            for key in [
                "editor.shared",
                "editor.button_changed",
                "editor.button_deleted",
                "editor.tile_changed",
                "editor.tile_deleted",
            ] {
                let text = t!(key, count = count);
                assert!(text.contains(&format!("· {count}")), "{key} {text}");
            }
        }
    }
}

/// The noun on Create must also identify a saved or deleted shared tile.
#[test]
fn tile_names_match_across_the_dock_creation_and_notices() {
    test_locale::warm();
    for (lang, word) in [("es", "mosaico"), ("tr", "karo")] {
        let _locale = test_locale::force(lang);
        for key in [
            "editor.new_tile",
            "dock.tab.tile",
            "editor.tile_changed",
            "editor.tile_deleted",
        ] {
            let text = t!(key, count = 2);
            assert!(text.to_lowercase().contains(word), "{key} {text}");
        }
    }
}
