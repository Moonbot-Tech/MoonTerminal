//! Sound catalog and picker regression coverage without a running GPUI app.

use super::{Catalog, Source};

/// Removing path normalization duplicates a folder sound and selects default playback.
/// The picker must select the existing flat file instead of appending a missing-name row.
#[test]
fn sound_archive_name_resolves_and_has_one_selected_catalog_row() {
    let mut catalog = Catalog::embedded();
    let mut hook = catalog.entries()[0].clone();
    hook.stem = "hook".into();
    hook.label = "hook".into();
    hook.ordinal = None;
    hook.source = Source::Folder;
    catalog.add(hook).expect("add fixture sound");
    assert_eq!(
        catalog.find("sounds/hook").map(|e| e.stem.as_str()),
        Some("hook")
    );
    assert!(catalog.find("sounds/").is_none());
    super::super::CATALOG.with(|slot| *slot.borrow_mut() = catalog);

    let choices = crate::panels::common::SoundChoices::for_current("sounds/hook");
    assert_eq!(
        choices
            .stems
            .iter()
            .filter(|stem| stem.as_str() == "hook")
            .count(),
        1
    );
    assert_eq!(
        choices.selected.map(|i| choices.stems[i].as_str()),
        Some("hook")
    );
}

#[test]
fn btc_alarm_options_preserve_custom_numbers_without_clamping_larger_ones() {
    let mut catalog = Catalog::embedded();
    for n in [42, 256] {
        let mut entry = catalog.entries()[0].clone();
        entry.ordinal = Some(n);
        entry.stem = format!("alarm{n}");
        entry.label = entry.stem.clone();
        entry.source = Source::Folder;
        catalog.add(entry).unwrap();
    }
    super::super::CATALOG.with(|slot| *slot.borrow_mut() = catalog);
    let options = super::super::ordinals::<u8>();
    assert_eq!(options[0].0, 1);
    assert_eq!(options.last(), Some(&(42, "alarm42".to_string())));
    assert_eq!(super::super::ordinals::<i32>().last().unwrap().0, 256);
}
