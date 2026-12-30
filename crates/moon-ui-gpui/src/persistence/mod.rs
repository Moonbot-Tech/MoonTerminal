//! File-backed layout persistence: chart-tab specs, Classic dock states, shared Auto dock
//! topology, table column layouts, and the stable panel-identity map used to reconcile the others.

pub(crate) mod auto_dock_persist;
pub(crate) mod chart_persist;
pub(crate) mod coordinator;
pub(crate) mod dock_persist;
pub(crate) mod panel_meta;
pub(crate) mod preset_commit;
pub(crate) mod table_persist;
pub(crate) mod window_state_persist;

use std::path::{Path, PathBuf};

/// The path the user chose, with the ending of the name that was offered when he typed none. The
/// system asked whether to replace the name as it was typed and no other, so one that the ending
/// makes and that is taken gets a number.
pub(crate) fn with_ending(path: PathBuf, offered: &str, taken: impl Fn(&Path) -> bool) -> PathBuf {
    let Some(ending) = Path::new(offered).extension() else {
        return path;
    };
    if path
        .extension()
        .is_some_and(|own| own.eq_ignore_ascii_case(ending))
    {
        return path;
    }
    let ending = ending.to_string_lossy();
    let named = |number: &str| {
        let mut name = path.clone().into_os_string();
        name.push(format!("{number}.{ending}"));
        PathBuf::from(name)
    };
    std::iter::once(named(""))
        .chain(numbered_suffixes().map(|number| named(&number)))
        .find(|path| !taken(path))
        .unwrap_or(path)
}

/// What tells a second one of a name from the first.
pub(crate) fn numbered_suffixes() -> impl Iterator<Item = String> {
    (2..).map(|n| format!(" ({n})"))
}
