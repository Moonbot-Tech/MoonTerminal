//! Naming and textual field edits shared by strategy creation and paste.

use std::collections::HashSet;

/// Field name through which moonproto stores `StrategySnapshot::strategy_name`.
pub const STRATEGY_NAME_FIELD: &str = "StrategyName";

/// Replaces a named field value or appends it when absent.
pub fn set_field(fields: &mut Vec<(String, String)>, name: &str, value: &str) {
    if let Some(slot) = fields.iter_mut().find(|(n, _)| n == name) {
        slot.1 = value.to_string();
    } else {
        fields.push((name.to_string(), value.to_string()));
    }
}

/// Returns whether the text between brackets marks a copy rather than being part of the name.
///
/// ASCII digits only: a full-width `（2）` or an Arabic-Indic `٢` is somebody's actual name,
/// not an ordinal this code wrote.
fn is_copy_marker(inner: &str) -> bool {
    inner == "copy" || (!inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit()))
}

/// Strips one LEADING `(N) ` or `(copy) ` marker, returning the rest of the name.
///
/// `None` when the name does not open with a bare marker (`(v2) Grid` is a version tag,
/// `((2)) S` nests a bracket inside the marker) or when stripping would leave nothing.
///
/// The separating space is NOT required. This code only ever writes `"(N) Base"`, but the copy
/// dialog's name box is user-editable: deleting that space must not make the next copy nest into
/// `(2) (2)Grid`. The price is that a name deliberately authored as `(2)Grid` is reduced to
/// `Grid` when copied — a cosmetic loss, chosen over an accumulating one.
fn strip_leading_affix(s: &str) -> Option<&str> {
    let rest = s.strip_prefix('(')?;
    let close = rest.find(')')?;
    let inner = &rest[..close];
    // A bracket inside the marker means the first `)` is not the marker's own.
    if inner.contains('(') || !is_copy_marker(inner) {
        return None;
    }
    let tail = rest[close + 1..].trim_start();
    (!tail.is_empty()).then_some(tail)
}

/// Strips one trailing ` (N)` or ` (copy)` marker.
///
/// Accepting both leading and trailing forms keeps existing names from collecting a marker at
/// each end when copied.
fn strip_trailing_affix(s: &str) -> Option<&str> {
    let open = s.rfind(" (")?;
    let inner = s[open + 2..].strip_suffix(')')?;
    if !is_copy_marker(inner) {
        return None;
    }
    let head = s[..open].trim_end();
    (!head.is_empty()).then_some(head)
}

/// Returns a name with every copy marker removed, from either end.
///
/// `(2) (3) www` and `(2) S (3)` reduce to `www` and `S`; `(v2) Grid` and `Grid (v2 beta)` are
/// left alone, and so is a name made entirely of markers.
fn base_name(name: &str) -> &str {
    let mut s = name.trim();
    loop {
        // No re-trim: `s` starts trimmed, and neither stripper can reintroduce whitespace —
        // the leading one `trim_start`s its tail and keeps the already-trimmed end, the
        // trailing one `trim_end`s its head and keeps the already-trimmed start.
        if let Some(rest) = strip_leading_affix(s) {
            s = rest;
        } else if let Some(head) = strip_trailing_affix(s) {
            s = head;
        } else {
            break;
        }
    }
    s
}

/// Returns `desired` unchanged when it is free.
///
/// Uses Unicode lowercase keys for both the requested name and each copy candidate,
/// so their original spelling survives even when collision checks ignore case.
///
/// On collision, strips the existing copy markers and returns `(N) Base` with the
/// smallest free `N` starting at two. The ordinal leads because the strategy column is narrow
/// and truncates from the right: a trailing `(4)` is the first thing lost, which is exactly
/// the part that tells two copies apart.
pub fn unique_name(taken: &HashSet<String>, desired: &str) -> String {
    let taken_keys: HashSet<_> = taken.iter().map(|name| name.to_lowercase()).collect();
    if !taken_keys.contains(&desired.to_lowercase()) {
        return desired.to_string();
    }
    let base = base_name(desired);
    for n in 2.. {
        let cand = format!("({n}) {base}");
        if !taken_keys.contains(&cand.to_lowercase()) {
            return cand;
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests;
