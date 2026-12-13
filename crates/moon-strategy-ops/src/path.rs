//! Splitting a strategy's flat `folder_path` into folder names, and joining them back.
//!
//! The encoding is MoonProto's (`moonproto::split_strategy_path` / `join_strategy_path`, MoonBot
//! 7.74 F6+): `/` separates names only outside double quotes, a name holding `/` or `"` is quoted
//! whole, and a `"` inside it is doubled. So `"EMA/USDT"` is ONE folder named `EMA/USDT`, while
//! `EMA/USDT` is two. These helpers are the terminal's one splitter, shared by the desktop
//! Strategies window, Analytics and the Telegram Mini App; nothing infers folder boundaries from
//! whitespace.

/// Decodes a folder path into folder names; the root (empty path) has none.
///
/// A path the library rejects (malformed quoting, an empty segment such as `A//B` or a trailing
/// `/`, a line break, or over 255 bytes) is still shown rather than dropped: it is split on every
/// `/` with empty segments discarded, which is how such text read before quoting existed.
pub fn split_path(path: &str) -> Vec<String> {
    moonproto::split_strategy_path(path).unwrap_or_else(|_| {
        path.split('/')
            .filter(|segment| !segment.is_empty())
            .map(str::to_string)
            .collect()
    })
}

/// Iterates the folder names of a path, decoded through [`split_path`].
pub fn path_segments(path: &str) -> impl Iterator<Item = String> {
    split_path(path).into_iter()
}

/// Encodes folder names into a path, inverting [`split_path`]: a name holding `/` or `"` is
/// quoted.
///
/// Names the library refuses to encode (empty, a line break or NUL, or a path over 255 bytes) are
/// still encoded the same way, without its checks, so a key stays stable and a slash inside a name
/// never turns into a nested folder; the library's validator refuses such a path before it is sent.
pub fn join_path(parts: &[String]) -> String {
    moonproto::join_strategy_path(parts).unwrap_or_else(|_| {
        parts
            .iter()
            .map(|name| {
                if name.contains(['/', '"']) {
                    format!("\"{}\"", name.replace('"', "\"\""))
                } else {
                    name.clone()
                }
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
pub fn path_starts_with(folder_path: &str, prefix: &[String]) -> bool {
    prefix.is_empty() || starts_with(&split_path(folder_path), prefix)
}

#[cfg(test)]
mod tests;
