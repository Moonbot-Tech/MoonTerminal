//! Every language and system has a picture that decodes.

use moon_core::config::Language;

use super::{System, load};

/// A language added without its flag, or a file this decoder cannot read, would show an empty circle.
#[test]
fn every_language_and_system_has_its_mark() {
    for language in Language::ALL {
        let file = format!("flags/{}.svg", language.code());
        assert!(load(&file, None).is_some(), "{file}");
    }
    for system in [System::Windows, System::Linux, System::MacOs] {
        assert!(load(system.file(), Some(0)).is_some(), "{system:?}");
    }
}
