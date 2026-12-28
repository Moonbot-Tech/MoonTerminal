//! Single-line labels that a log reader can remove without knowing the private name.

use std::fmt::{self, Display, Write};

/// Keep the closing delimiter unique and the entire name on the same log line.
pub(super) fn write_quoted(f: &mut fmt::Formatter<'_>, name: &str) -> fmt::Result {
    f.write_str(" «")?;
    for ch in name.chars() {
        f.write_char(match ch {
            '»' => '>',
            '\r' | '\n' | '\t' => ' ',
            other => other,
        })?;
    }
    f.write_char('»')
}

/// An unresolved selection or a new copy must not borrow another strategy's identity.
pub fn strat_label(id: Option<u64>, name: &str) -> impl Display + '_ {
    fmt::from_fn(move |f| {
        match id {
            Some(id) if id != 0 => write!(f, "strat {id}")?,
            _ => f.write_str("strat ?")?,
        }
        if name.is_empty() {
            return Ok(());
        }
        write_quoted(f, name)
    })
}

/// Mark a group name as one removable value.
pub fn group_label(name: &str) -> impl Display + '_ {
    fmt::from_fn(move |f| {
        f.write_str("group")?;
        write_quoted(f, name)
    })
}

/// Preserve the preset kind so readers can distinguish built-in presets.
pub fn preset_label(name: &str) -> impl Display + '_ {
    fmt::from_fn(move |f| {
        f.write_str("preset")?;
        write_quoted(f, name)
    })
}

#[cfg(test)]
mod tests;
