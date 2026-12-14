//! Splitting a strategy's flat `folder_path` into folder names, and joining them back.
//!
//! The encoding is MoonProto's and only MoonProto's (`moonproto::split_strategy_path` /
//! `join_strategy_path`, MoonBot 7.74 F6+): `/` separates names only outside double quotes, a name
//! holding `/` or `"` is quoted whole, and a `"` inside it is doubled. So `"EMA/USDT"` is ONE
//! folder named `EMA/USDT`, while `EMA/USDT` is two. This module owns no separator rule of its own:
//! the desktop Strategies window, Analytics and the Telegram Mini App all read folder names
//! through it, and it asks the library.

/// Decodes a folder path into folder names; the root (empty path) has none.
///
/// A path the library rejects (malformed quoting, an empty segment such as `A//B` or a trailing
/// `/`, a line break, or over 255 bytes) is ONE folder named by its whole raw text. The library
/// gives no names for it either: its folder tree keeps the raw path as one folder key of its own
/// (`StratsState::add_folder_path`, "without inventing more ancestors" past the leading segments
/// it could decode), so splitting it on its slashes here would be the terminal guessing a layout
/// the library refused to read.
pub fn split_path(path: &str) -> Vec<String> {
    moonproto::split_strategy_path(path).unwrap_or_else(|_| vec![path.to_string()])
}

/// Iterates the folder names of a path, decoded through [`split_path`].
pub fn path_segments(path: &str) -> impl Iterator<Item = String> {
    split_path(path).into_iter()
}

/// Encodes folder names into a path, inverting [`split_path`].
///
/// When the library refuses the whole path — over 255 bytes, which a deep move can produce, or a
/// name it cannot carry — each name is still encoded by the library on its own and the encoded
/// names joined by the separator, so a slash inside a name never turns into a nested folder and
/// the key stays stable; moonproto's validator then refuses such a path before it is sent. A name
/// the library refuses even alone (empty, a line break or NUL, or a single name over the limit) is
/// kept verbatim, so the one-folder name [`split_path`] made of such a rejected path joins back to
/// that same raw path. A rejected path the library CAN encode as one name (`A//B`) joins to its
/// quoted spelling (`"A//B"`), the key every caller compares through this same round trip.
pub fn join_path(parts: &[String]) -> String {
    moonproto::join_strategy_path(parts).unwrap_or_else(|_| {
        parts
            .iter()
            .map(|name| {
                moonproto::join_strategy_path(std::slice::from_ref(name))
                    .unwrap_or_else(|_| name.clone())
            })
            .collect::<Vec<_>>()
            .join("/")
    })
}

/// Encoded path of every folder a path passes through, outermost first: `A/"B/C"` gives `A` and
/// `A/"B/C"`. These are the folder keys; joining decoded names with a bare `/` instead would make
/// a folder named `B/C` collide with `B` holding `C`.
pub fn path_prefixes(path: &str) -> Vec<String> {
    let parts = split_path(path);
    (1..=parts.len())
        .map(|depth| join_path(&parts[..depth]))
        .collect()
}

/// Returns whether `path` starts with `prefix` segment by segment, preserving data case.
pub fn starts_with(path: &[String], prefix: &[String]) -> bool {
    path.len() >= prefix.len() && prefix.iter().zip(path).all(|(a, b)| a == b)
}

/// Returns whether a strategy's flat `folder_path` lies at or below a segment prefix.
///
/// Decoded through [`split_path`], the same names the tree shows, so each call allocates the
/// decoded path. Fine for a scan per click, selection change or tree rebuild; a walk that runs on
/// every repaint decodes once per run of rows sharing a folder and compares with [`starts_with`]
/// instead (the Distribution board's `board_scope`). A borrowing matcher that re-spelled the
/// quoting rule used to sit here; it was a second copy of MoonProto's rule.
pub fn path_starts_with(folder_path: &str, prefix: &[String]) -> bool {
    prefix.is_empty() || starts_with(&split_path(folder_path), prefix)
}

#[cfg(test)]
mod tests;
