//! Splitting a strategy's flat `folder_path` into folder names, and joining them back.
//!
//! The encoding is MoonProto's (`moonproto::split_strategy_path` / `join_strategy_path`, MoonBot
//! 7.74 F6+): `/` separates names only outside double quotes, a name holding `/` or `"` is quoted
//! whole, and a `"` inside it is doubled. So `"EMA/USDT"` is ONE folder named `EMA/USDT`, while
//! `EMA/USDT` is two. Decoding follows the library's `strategy_path` rule for the desktop
//! Strategies window, Analytics and the Telegram Mini App; nothing infers folder boundaries from
//! whitespace. `quoted_prefix` is a borrowing matcher for the hot tree filter, held equivalent to
//! [`split_path`] by `borrowed_prefix_matches_the_tree_even_on_malformed_paths`.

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
///
/// Compare borrowed segments on the row scan. Even after matching a quoted prefix, validate the
/// tail: a malformed path falls back to plain splitting as a whole, just like [`split_path`].
pub fn path_starts_with(folder_path: &str, prefix: &[String]) -> bool {
    if prefix.is_empty() {
        return true;
    }
    if folder_path.contains('"') {
        if let Some(matches) = quoted_prefix(folder_path, prefix) {
            return matches;
        }
    }
    let mut parts = folder_path.split('/').filter(|part| !part.is_empty());
    prefix
        .iter()
        .all(|name| parts.next() == Some(name.as_str()))
}

/// Match MoonProto's quoted spelling without materializing decoded names. None selects the
/// legacy fallback for a path the decoder rejects, including an invalid segment after a match.
fn quoted_prefix(path: &str, prefix: &[String]) -> Option<bool> {
    if path.len() > usize::from(u8::MAX) || path.contains(['\r', '\n', '\0']) {
        return None;
    }
    let mut quoted = false;
    let mut expected = prefix.iter();
    let mut matches = true;
    for raw in path.split(|c| {
        if c == '"' {
            quoted = !quoted;
        }
        c == '/' && !quoted
    }) {
        let part = expected.next();
        if raw.contains('"') {
            let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
            if inner.is_empty() || inner.split("\"\"").any(|s| s.contains('"')) {
                return None;
            }
            if let Some(name) = part {
                matches &= inner.split("\"\"").eq(name.split('"'));
            }
        } else if raw.is_empty() {
            return None;
        } else if let Some(name) = part {
            matches &= raw == name;
        }
    }
    Some(matches && expected.next().is_none())
}

#[cfg(test)]
mod tests;
