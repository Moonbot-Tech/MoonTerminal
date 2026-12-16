//! The saved AI access: what each shape of the file grants, and what outlives a core.

use super::super::schema::SettingsFile;
use super::super::{AppConfig, ServerConfig};
use super::*;

/// The section a `settings.toml` with `text` reads as.
fn read(text: &str) -> AiAccessConfig {
    toml::from_str::<SettingsFile>(text)
        .expect("one unreadable section must not cost the file")
        .ai_access
}

/// Regression target: an older file, or a section from a newer build, opening the terminal to AI.
#[test]
fn a_file_without_a_readable_section_is_switched_off() {
    assert!(!read("version = 18\n").enabled);
    let newer =
        "[ai_access]\nenabled = true\n[[ai_access.cores]]\ncore = 3\nscopes = [\"withdraw\"]\n";
    assert_eq!(read(newer), AiAccessConfig::default());
    assert!(read("[ai_access]\nenabled = true\nlater = 1\n").enabled);
}

/// Regression target: an excluded core read as one the file does not name.
#[test]
fn a_core_is_read_unless_its_own_entry_says_otherwise() {
    let access = read(
        "[ai_access]\nenabled = true\n\
         [[ai_access.cores]]\ncore = 2\nscopes = []\n\
         [[ai_access.cores]]\ncore = 3\nscopes = [\"read\", \"trading\"]\n\
         [[ai_access.cores]]\ncore = 4\nscopes = [\"trading\"]\n\
         [[ai_access.cores]]\ncore = 5\nscopes = [\"read\"]\n\
         [[ai_access.cores]]\ncore = 5\nscopes = []\n",
    );
    let allowed = |scope| {
        (1..=5)
            .filter(|&core| access.allows(core, scope))
            .collect::<Vec<_>>()
    };
    assert_eq!(allowed(Scope::Read), [1, 3]);
    assert_eq!(allowed(Scope::Trading), [3]);
}

fn server(uid: u64, name: &str) -> ServerConfig {
    ServerConfig {
        id: uid,
        uid,
        name: name.into(),
        ..toml::from_str("id = 0").expect("ServerConfig must deserialize from defaults")
    }
}

/// Regression target: rights staying in the file after their core is deleted, or an exclusion
/// leaving with a core that can return.
#[test]
fn rights_leave_with_their_core_on_the_next_save() {
    let mut config =
        AppConfig::headless(vec![server(1, "one"), server(2, "two"), server(3, "three")]);
    config.ai_access.set_scopes(3, Vec::new());
    // Excluded without an empty list, as a hand-edited file can hold it.
    config.ai_access.set_scopes(4, vec![Scope::Trading]);
    config.ai_access.set_scopes(1, Vec::new());
    config
        .ai_access
        .set_scopes(2, vec![Scope::Read, Scope::Trading]);
    config.servers.retain(|server| server.uid == 1);
    let text = toml::to_string(&config.persistence_snapshot().unwrap().0.split_files().1).unwrap();
    let saved = read(&text);
    assert!(!saved.allows(1, Scope::Read));
    assert!(!saved.allows(2, Scope::Trading));
    assert!(!saved.allows(3, Scope::Read) && !saved.allows(4, Scope::Read));
    assert_eq!(saved.cores.len(), 3);

    config.ai_access.set_scopes(1, vec![Scope::Read]);
    config.ai_access.set_scopes(3, vec![Scope::Read]);
    config.ai_access.set_scopes(4, vec![Scope::Read]);
    assert_eq!(config.ai_access, AiAccessConfig::default());
}
