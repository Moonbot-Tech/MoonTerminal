//! One strategy as MoonBot's text: the block its strategy window exports and its backtest library
//! reads.
//!
//! Only the block is here. What a clipboard adds around it — folders, defaults written out,
//! chapters — belongs to the window that copies.

#[cfg(test)]
mod tests;

/// Line break of the written text. MoonBot writes its own exports with CRLF.
pub const EOL: &str = "\r\n";

/// The strategy-format version the written values are expressed in.
///
/// MoonBot treats a strategy text WITHOUT this line as version 0 and upgrades it on paste, which
/// overwrites several parameters with values derived from older settings. The terminal's values
/// come from a live core and are already current, so the text declares the version MoonBot's own
/// export declares today.
const STRATEGY_TEXT_VERSION: u32 = 12;

/// Keys the block's header owns. A strategy never carries them from a core, but one parsed from a
/// MoonBot export does, and writing them twice would make MoonBot read the second as a field.
const HEADER_KEYS: [&str; 4] = ["Active", "FVersion", "FIntID", "FLastEditDate"];

/// Whether the block's header writes this key, whatever its case.
fn is_header_key(key: &str) -> bool {
    HEADER_KEYS.iter().any(|h| h.eq_ignore_ascii_case(key))
}

/// The value with its line breaks turned into spaces: MoonBot's format is one field per line,
/// and a break inside a value would cut it there and turn the rest into a line of its own.
pub fn one_line(value: &str) -> String {
    value.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

/// Append one `##Begin_Strategy` block.
///
/// The header order is fixed: MoonBot reads the line right after `##Begin_Strategy` as `Active`
/// and refuses the strategy otherwise, then looks for `FVersion` on the next line.
///
/// Args:
///     out: The text to append to.
///     active: Whether the strategy's checkbox is on.
///     fields: Field names and values in the order to write them. A key of the header is left out.
pub fn push_strategy<K: AsRef<str>, V: AsRef<str>>(
    out: &mut String,
    active: bool,
    fields: impl IntoIterator<Item = (K, V)>,
) {
    out.push_str("##Begin_Strategy");
    out.push_str(EOL);
    // MoonBot's true is -1.
    out.push_str(if active {
        "   Active=-1"
    } else {
        "   Active=0"
    });
    out.push_str(EOL);
    out.push_str(&format!("   FVersion={STRATEGY_TEXT_VERSION}"));
    out.push_str(EOL);
    for (key, value) in fields {
        let key = key.as_ref();
        if is_header_key(key) {
            continue;
        }
        out.push_str(&format!("  {key}={}", one_line(value.as_ref())));
        out.push_str(EOL);
    }
    out.push_str("##End_Strategy");
    out.push_str(EOL);
}
