//! MoonBot message exports use explicit strategy and folder boundaries and literal field values.
//!
//! The values are the TEXT OF MOONBOT'S PARAMETER GRID, not the wire values: booleans come as
//! `YES`/`NO`, decimals with their display precision (`0.5000`), and large numbers with the grid's
//! magnitude suffix — `30k`, `1000M`, `1E11k`. The core's parser refuses the suffixed forms, so
//! they are expanded here, where the text is still known to be MoonBot's.
//!
//! [`write`] produces the same format for the terminal's own copy, so a strategy or a folder
//! copied here pastes into MoonBot's strategy window as well as into another terminal (#884).
//!
//! MoonBot's chapter clipboard — «Copy Chapter» / «Add Chapter» on a strategy-editor header — is
//! a third text of the same family: [`write_partial`] and [`parse_partial`] carry one or more
//! sections' values, which paste onto existing strategies rather than create one (#543).

use super::{ClipItem, STRATEGY_NAME_FIELD};
use moon_core::feed::{SchemaField, SchemaKind};

#[cfg(test)]
mod tests;

/// Line break of the written text. MoonBot writes its own exports with CRLF.
const EOL: &str = "\r\n";

/// The strategy-format version the written values are expressed in.
///
/// MoonBot treats a strategy text WITHOUT this line as version 0 and upgrades it on paste, which
/// overwrites several parameters with values derived from older settings. The terminal's values
/// come from a live core and are already current, so the text declares the version MoonBot's own
/// export declares today.
const STRATEGY_TEXT_VERSION: u32 = 12;

/// Kind MoonBot gives a strategy whose text has no `SignalType` line — its default for a new one.
const DEFAULT_SIGNAL_TYPE: &str = "DropsDetection";

/// Keys the written header owns. A clip item never carries them from a core, but one parsed from a
/// MoonBot export does, and writing them twice would make MoonBot read the second as a field.
const HEADER_KEYS: [&str; 4] = ["Active", "FVersion", "FIntID", "FLastEditDate"];

/// Fields MoonBot's own export writes even when they hold their default value; every other field
/// is written only when it differs from the default.
const ALWAYS_WRITTEN: [&str; 17] = [
    "StrategyName",
    "SignalType",
    "UseStopLoss",
    "StopLoss",
    "AllowedDrop",
    "SecondStopLoss",
    "StopLoss3",
    "AllowedDrop3",
    "UseTrailing",
    "TrailingPercent",
    "UseTakeProfit",
    "TakeProfit",
    "AutoCancelBuy",
    "buyPrice",
    "Use30SecOldASK",
    "CoinsBlackList",
    "SellPrice",
];

/// The kind-specific additions to [`ALWAYS_WRITTEN`], keyed by the kind's `SignalType`.
const ALWAYS_WRITTEN_BY_KIND: [(&str, &[&str]); 3] = [
    (
        "Telegram",
        &[
            "TlgUseBuyDipWords",
            "AutoCancelLowerBuy",
            "TlgBuyDipPrice",
            "UseSignalStops",
        ],
    ),
    (
        "DropsDetection",
        &[
            "DropsPriceDelta",
            "DropsPriceIsLow",
            "DropsMaxTime",
            "DropsPriceMA",
            "DropsLastPriceMA",
        ],
    ),
    (
        "Volumes",
        &[
            "VolShortInterval",
            "VolShortPriseRaise",
            "VolLongInterval",
            "VolBvToSvShort",
        ],
    ),
];

/// One node of the folder tree the written text nests: strategies and subfolders in the order the
/// clip first mentions them.
#[derive(Default)]
struct FolderNode {
    children: Vec<FolderChild>,
}

/// A child of a [`FolderNode`].
enum FolderChild {
    /// Index into the written entries.
    Strategy(usize),
    Folder(String, FolderNode),
}

impl FolderNode {
    /// The subfolder named `name`, created at the end of the children when it is new.
    fn folder(&mut self, name: &str) -> &mut FolderNode {
        let at = self
            .children
            .iter()
            .position(|child| matches!(child, FolderChild::Folder(n, _) if n == name));
        let at = at.unwrap_or_else(|| {
            self.children
                .push(FolderChild::Folder(name.to_string(), FolderNode::default()));
            self.children.len() - 1
        });
        match &mut self.children[at] {
            FolderChild::Folder(_, node) => node,
            FolderChild::Strategy(_) => unreachable!("position matched a folder"),
        }
    }
}

/// Write strategies as MoonBot's strategy-window export, which its «Вставить» accepts.
///
/// The text opens the way MoonBot's paste recognises it: `#Begin_Folder` when the clip holds a
/// folder, `##Begin_Strategy` for one loose strategy, `##MultiSelection` for several. With
/// folders AND loose strategies at the top (a whole core), the folders come first, since MoonBot
/// reads such a text only when it opens with a folder; the loose strategies then land in the
/// folder the paste targets, as they do in the terminal.
///
/// Args:
///     entries: Each copied strategy with the schema kind of the core it was copied from, `None`
///         when that core has no schema; the kind supplies the default of a field the strategy
///         omits because it holds its default.
///
/// Returns:
///     The text, CRLF line breaks; empty for an empty clip.
pub(super) fn write(entries: &[(&ClipItem, Option<&SchemaKind>)]) -> String {
    let mut root = FolderNode::default();
    for (index, (item, _)) in entries.iter().enumerate() {
        let mut node = &mut root;
        for segment in &item.rel_path {
            node = node.folder(segment);
        }
        node.children.push(FolderChild::Strategy(index));
    }
    let mut out = String::new();
    let has_folder = root
        .children
        .iter()
        .any(|child| matches!(child, FolderChild::Folder(..)));
    if has_folder {
        let (folders, loose): (Vec<_>, Vec<_>) = root
            .children
            .into_iter()
            .partition(|child| matches!(child, FolderChild::Folder(..)));
        for child in folders.into_iter().chain(loose) {
            write_child(&mut out, child, entries);
        }
    } else {
        if root.children.len() > 1 {
            out.push_str("##MultiSelection");
            out.push_str(EOL);
        }
        for child in root.children {
            write_child(&mut out, child, entries);
        }
    }
    out
}

/// Append one strategy, or one folder with everything inside it.
fn write_child(out: &mut String, child: FolderChild, entries: &[(&ClipItem, Option<&SchemaKind>)]) {
    match child {
        FolderChild::Strategy(index) => {
            let (item, kind) = entries[index];
            write_strategy(out, item, kind);
        }
        FolderChild::Folder(name, node) => {
            out.push_str("#Begin_Folder ");
            out.push_str(&one_line(&name));
            out.push_str(EOL);
            for child in node.children {
                write_child(out, child, entries);
            }
            out.push_str("#End_Folder");
            out.push_str(EOL);
        }
    }
}

/// Append one `##Begin_Strategy` block.
///
/// The header order is fixed: MoonBot reads the line right after `##Begin_Strategy` as `Active`
/// and refuses the strategy otherwise, then looks for `FVersion` on the next line. The checkbox
/// is written off, matching a paste done inside the terminal. The fields follow in the strategy's
/// own order — the core sends them in MoonBot's declaration order — and a field MoonBot always
/// writes but this strategy omits (it holds its default) is filled from the kind's schema.
fn write_strategy(out: &mut String, item: &ClipItem, kind: Option<&SchemaKind>) {
    let mut lines: Vec<(String, String)> = item
        .fields
        .iter()
        .filter(|(key, _)| !HEADER_KEYS.iter().any(|h| h.eq_ignore_ascii_case(key)))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let has = |lines: &[(String, String)], name: &str| {
        lines.iter().any(|(key, _)| key.eq_ignore_ascii_case(name))
    };
    if !has(&lines, STRATEGY_NAME_FIELD) {
        lines.insert(0, (STRATEGY_NAME_FIELD.to_string(), item.name.clone()));
    }
    if let Some(kind) = kind {
        let signal = lines
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("SignalType"))
            .map(|(_, value)| value.clone())
            .or_else(|| schema_field(kind, "SignalType").map(default_text));
        let by_kind = ALWAYS_WRITTEN_BY_KIND
            .iter()
            .find(|(name, _)| {
                signal
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(name))
            })
            .map_or(&[][..], |(_, fields)| *fields);
        for name in ALWAYS_WRITTEN.iter().chain(by_kind) {
            if has(&lines, name) {
                continue;
            }
            let Some(field) = schema_field(kind, name) else {
                continue;
            };
            let line = (field.name.clone(), default_text(field));
            if field.name.eq_ignore_ascii_case("SignalType") {
                // Beside its neighbours at the top of MoonBot's own export, not at the end.
                let after = lines
                    .iter()
                    .rposition(|(key, _)| {
                        ["StrategyName", "Comment", "LastEditDate"]
                            .iter()
                            .any(|n| key.eq_ignore_ascii_case(n))
                    })
                    .map_or(0, |at| at + 1);
                lines.insert(after, line);
            } else {
                lines.push(line);
            }
        }
    }
    out.push_str("##Begin_Strategy");
    out.push_str(EOL);
    out.push_str("   Active=0");
    out.push_str(EOL);
    out.push_str(&format!("   FVersion={STRATEGY_TEXT_VERSION}"));
    out.push_str(EOL);
    for (key, value) in lines {
        let value = match kind.and_then(|kind| schema_field(kind, &key)) {
            Some(field) if field.type_name == "Bool" => bool_text(&value),
            _ => value,
        };
        out.push_str(&format!("  {key}={}", one_line(&value)));
        out.push_str(EOL);
    }
    out.push_str("##End_Strategy");
    out.push_str(EOL);
}

/// The schema field `name` of `kind`, matched without regard to case.
fn schema_field<'a>(kind: &'a SchemaKind, name: &str) -> Option<&'a SchemaField> {
    kind.sections
        .iter()
        .flat_map(|section| &section.fields)
        .find(|field| field.name.eq_ignore_ascii_case(name))
}

/// The text of a field's default. A schema states a default only when it is not zero, so an
/// absent one is the zero of the field's type.
fn default_text(field: &SchemaField) -> String {
    match (&field.default, field.type_name.as_str()) {
        (Some(value), "Bool") => bool_text(value),
        (Some(value), _) => value.clone(),
        (None, "Bool") => "NO".to_string(),
        (None, "String") => String::new(),
        (None, _) => "0".to_string(),
    }
}

/// A checkbox value spelled the way MoonBot's export spells it; any other text is kept.
fn bool_text(value: &str) -> String {
    match value.trim() {
        v if v.eq_ignore_ascii_case("yes") || v == "1" || v.eq_ignore_ascii_case("true") => {
            "YES".to_string()
        }
        v if v.eq_ignore_ascii_case("no") || v == "0" || v.eq_ignore_ascii_case("false") => {
            "NO".to_string()
        }
        _ => value.to_string(),
    }
}

/// The value with its line breaks turned into spaces: MoonBot's format is one field per line,
/// and a break inside a value would cut it there and turn the rest into a line of its own.
fn one_line(value: &str) -> String {
    value.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

/// The text inside one Markdown code fence, or the text itself when it is not fenced.
///
/// A strategy shared through a chat often arrives wrapped in a fence; the fence is not part of
/// MoonBot's format, so both readers below strip it first.
///
/// Returns:
///     `None` for an opened fence that never closes.
fn unfence(text: &str) -> Option<&str> {
    let text = text.trim().trim_start_matches('\u{feff}');
    if text.starts_with("```") {
        let (_, body) = text.split_once('\n')?;
        body.trim_end().strip_suffix("```")
    } else {
        Some(text)
    }
}

/// MoonBot's clipboard for one or more strategy-editor chapters: field values that are applied
/// onto EXISTING strategies, never a strategy of their own.
///
/// MoonBot writes it from a chapter header's «Copy Chapter» and grows it with «Add Chapter»; the
/// terminal writes the same text from its section list, so either side pastes the other's copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::strategies) struct PartialClip {
    /// The chapter names, joined with `, ` as MoonBot joins them; shown to the operator only.
    pub chapters: String,
    /// Field name and value pairs in text order, values in MoonBot's grid text.
    pub fields: Vec<(String, String)>,
}

/// First line of a [`PartialClip`] text.
const PARTIAL_BEGIN: &str = "##Begin_Partial";
/// Prefix of a [`PartialClip`] text's second line, which carries the chapter names.
const PARTIAL_CHAPTERS: &str = "#Chapters=";
/// Last line of a [`PartialClip`] text.
const PARTIAL_END: &str = "##End_Partial";

/// Write a chapter clipboard exactly the way MoonBot's «Copy Chapter» writes it.
///
/// MoonBot's reader is strict about the shape: the first line must be the begin marker, the
/// second the chapter line, and every field line `Name=value` with nothing before the name — a
/// name it cannot match to a field is dropped silently, so an indented line would be lost there.
///
/// Args:
///     clip: The chapters and the fields, values already in MoonBot's grid text.
///
/// Returns:
///     The text, CRLF line breaks, ending on the end marker as MoonBot's own copy does.
pub(in crate::strategies) fn write_partial(clip: &PartialClip) -> String {
    let mut out = String::new();
    out.push_str(PARTIAL_BEGIN);
    out.push_str(EOL);
    out.push_str(PARTIAL_CHAPTERS);
    out.push_str(&one_line(&clip.chapters));
    out.push_str(EOL);
    for (key, value) in &clip.fields {
        out.push_str(key);
        out.push('=');
        out.push_str(&one_line(value));
        out.push_str(EOL);
    }
    out.push_str(PARTIAL_END);
    out
}

/// Read a chapter clipboard written by MoonBot's «Copy Chapter» / «Add Chapter» or by
/// [`write_partial`].
///
/// Atomic like [`parse`]: a field line without `=` rejects the whole text rather than applying
/// what came before it. A name repeated later keeps its first value, the one MoonBot's own paste
/// reads. Nothing after the end marker is read.
///
/// Args:
///     text: Clipboard text, optionally wrapped in a Markdown code fence.
///
/// Returns:
///     The clip, or `None` when the text is not a chapter clipboard, names no chapter, or holds no
///     field at all.
pub(in crate::strategies) fn parse_partial(text: &str) -> Option<PartialClip> {
    let text = unfence(text)?;
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    if !lines.next()?.trim().eq_ignore_ascii_case(PARTIAL_BEGIN) {
        return None;
    }
    let chapters_line = lines.next()?.trim();
    let chapters = chapters_line
        .get(..PARTIAL_CHAPTERS.len())
        .filter(|head| head.eq_ignore_ascii_case(PARTIAL_CHAPTERS))
        .map(|_| chapters_line[PARTIAL_CHAPTERS.len()..].trim())
        .filter(|chapters| !chapters.is_empty())?;
    let mut fields: Vec<(String, String)> = Vec::new();
    for line in lines {
        if line.trim().eq_ignore_ascii_case(PARTIAL_END) {
            break;
        }
        let (key, value) = line.split_once('=')?;
        let key = key.trim();
        if key.is_empty() {
            return None;
        }
        if fields
            .iter()
            .any(|(seen, _)| seen.eq_ignore_ascii_case(key))
        {
            continue;
        }
        // Literal, like a strategy export: the value is everything after the first `=`.
        fields.push((key.to_string(), value.to_string()));
    }
    (!fields.is_empty()).then(|| PartialClip {
        chapters: chapters.to_string(),
        fields,
    })
}

/// A field's value spelled in MoonBot's grid text, the form a chapter clipboard carries.
///
/// A checkbox is rewritten — the terminal stages `Yes`/`No`, MoonBot writes `YES`/`NO` — and an
/// EMPTY non-string value becomes the zero of its type: a core omits a field equal to its default
/// and a schema states only non-zero defaults, so an unchecked box with no default reads back as
/// `""`, and written that way neither reader could tell it from a missing value.
/// Numbers are otherwise written as the plain text the core holds, which MoonBot's reader takes.
pub(in crate::strategies) fn grid_text(field: &SchemaField, value: &str) -> String {
    match field.type_name.as_str() {
        "String" => value.to_string(),
        "Bool" if value.trim().is_empty() => "NO".to_string(),
        "Bool" => bool_text(value),
        _ if value.trim().is_empty() => "0".to_string(),
        _ => value.to_string(),
    }
}

/// Whether the text is shaped like a strategy or folder export — whatever the destination core
/// makes of its kinds. Lets a paste that found no strategy it could place say "not for this core"
/// rather than "not a strategy".
///
/// A text cut short (no closing marker) is not counted: it is broken, not refused.
pub(in crate::strategies) fn looks_like_export(text: &str) -> bool {
    let Some(text) = unfence(text) else {
        return false;
    };
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let opens = lines.next().is_some_and(|first| {
        first == "##Begin_Strategy"
            || first == "##MultiSelection"
            || first.starts_with("#Begin_Folder ")
    });
    opens
        && lines
            .next_back()
            .is_some_and(|last| last == "##End_Strategy" || last == "#End_Folder")
}

/// Turn a chapter clipboard's value into the draft value the terminal's editor would stage for
/// `field`.
///
/// A checkbox becomes `Yes`/`No`, what its editor stages; a number loses MoonBot's grid magnitude
/// suffix (`30k`), which the core's parser refuses; a string is kept verbatim.
///
/// Returns:
///     `None` for a checkbox value that is neither yes nor no, which no draft can represent.
pub(in crate::strategies) fn draft_from_grid(field: &SchemaField, value: &str) -> Option<String> {
    match field.type_name.as_str() {
        "Bool" => match bool_text(value).as_str() {
            "YES" => Some("Yes".to_string()),
            // An empty value is an unchecked box, as `values_equal` reads it.
            "NO" | "" => Some("No".to_string()),
            _ => None,
        },
        "String" => Some(value.to_string()),
        _ => Some(expand_magnitude(value).unwrap_or_else(|| value.trim().to_string())),
    }
}

/// Parse a complete MoonBot export atomically; malformed or unsupported strategies reject the batch.
pub(super) fn parse(text: &str, kinds: &[SchemaKind]) -> Option<Vec<ClipItem>> {
    let text = unfence(text)?;
    let mut folders = Vec::new();
    let mut fields: Option<Vec<(String, String)>> = None;
    let mut items = Vec::new();
    for line in text.lines() {
        let marker = line.trim();
        if marker.is_empty() {
            continue;
        }
        // MoonBot's header for several selected strategies; it opens the text and holds no field.
        if marker == "##MultiSelection"
            && fields.is_none()
            && folders.is_empty()
            && items.is_empty()
        {
            continue;
        }
        if marker == "##Begin_Strategy" {
            if fields.is_some() {
                return None;
            }
            fields = Some(Vec::new());
        } else if marker == "##End_Strategy" {
            let fields = fields.take()?;
            let value = |name: &str| {
                fields
                    .iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.as_str())
            };
            let name = value(STRATEGY_NAME_FIELD)?;
            if name.trim().is_empty() {
                return None;
            }
            // No `SignalType` line means MoonBot's default kind, the way MoonBot loads it.
            let signal = value("SignalType").unwrap_or(DEFAULT_SIGNAL_TYPE).trim();
            let kind = kinds
                .iter()
                .filter(|kind| !moon_core::feed::strategy_kind_is_hidden(kind.ordinal))
                .find(|kind| kind.name.eq_ignore_ascii_case(signal))
                .or_else(|| {
                    // MoonBot's text export names its Drops kind DropsDetection.
                    kinds.iter().find(|kind| {
                        signal.eq_ignore_ascii_case("DropsDetection")
                            && kind.name.eq_ignore_ascii_case("Drops")
                    })
                })?;
            items.push(ClipItem {
                kind_ordinal: kind.ordinal,
                kind: kind.name.clone(),
                name: name.to_string(),
                rel_path: folders.clone(),
                fields: expand_grid_magnitudes(fields, kind),
                src: None,
            });
        } else if let Some(name) = marker.strip_prefix("#Begin_Folder ") {
            if fields.is_some() || name.trim().is_empty() {
                return None;
            }
            folders.push(name.trim().to_string());
        } else if marker == "#End_Folder" {
            if fields.is_some() {
                return None;
            }
            folders.pop()?;
        } else {
            let fields = fields.as_mut()?;
            let (key, value) = line.split_once('=')?;
            let key = key.trim();
            if key.is_empty()
                || fields
                    .iter()
                    .any(|(seen, _)| seen.eq_ignore_ascii_case(key))
            {
                return None;
            }
            // Unlike the terminal's former `[Strategy]` text, backslashes and equals signs are
            // literal here.
            fields.push((key.to_string(), value.to_string()));
        }
    }
    (fields.is_none() && folders.is_empty() && !items.is_empty()).then_some(items)
}

/// Expands the grid magnitude suffix in every NUMERIC field of `kind`; a string field keeps a
/// value like `10k` verbatim, and so does a field the destination schema does not know, since
/// only the schema says what the text means.
fn expand_grid_magnitudes(
    fields: Vec<(String, String)>,
    kind: &SchemaKind,
) -> Vec<(String, String)> {
    fields
        .into_iter()
        .map(|(key, value)| {
            let numeric = kind
                .sections
                .iter()
                .flat_map(|section| &section.fields)
                .find(|field| field.name.eq_ignore_ascii_case(&key))
                .is_some_and(|field| field.type_name != "String");
            let value = if numeric {
                expand_magnitude(&value).unwrap_or(value)
            } else {
                value
            };
            (key, value)
        })
        .collect()
}

/// Expands MoonBot's grid magnitude suffix — `k` for thousands, `M` for millions, either case as
/// MoonBot's own reader takes them (issue #606) — into the plain
/// number the core's field parser accepts: `30k` → `30000`, `20.00k` → `20000`, `1E11k` →
/// `100000000000000`. `None` when the text is not a number with such a suffix, so the caller keeps
/// it verbatim and the field parser stays the one place that decides what is refused.
///
/// Done as decimal text, not through a float: a shifted decimal point is exact for every mantissa
/// the grid prints, where `0.1 * 1000` already is not.
fn expand_magnitude(raw: &str) -> Option<String> {
    let text = raw.trim();
    let (mantissa, shift) = match text.as_bytes().last()? {
        b'k' | b'K' => (&text[..text.len() - 1], 3i32),
        b'M' | b'm' => (&text[..text.len() - 1], 6i32),
        _ => return None,
    };
    let (negative, unsigned) = match mantissa.as_bytes().first()? {
        b'-' => (true, &mantissa[1..]),
        b'+' => (false, &mantissa[1..]),
        _ => (false, mantissa),
    };
    // Delphi prints the exponent as `1E11`; the decimal separator of a grid value can be either.
    let (digits_part, exponent) = match unsigned.split_once(['E', 'e']) {
        // A range test, not `abs()`: `i32::MIN.abs()` wraps silently in this workspace
        // (`debug-assertions = false`) and would pass an exponent that then sizes a 2 GB string.
        Some((d, e)) => (d, e.parse::<i32>().ok().filter(|e| (-30..=30).contains(e))?),
        None => (unsigned, 0),
    };
    let (int_part, frac_part) = digits_part
        .split_once(['.', ','])
        .unwrap_or((digits_part, ""));
    if int_part.is_empty() && frac_part.is_empty()
        || !int_part.bytes().all(|c| c.is_ascii_digit())
        || !frac_part.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let digits = format!("{int_part}{frac_part}");
    let point = i32::try_from(int_part.len()).ok()? + exponent.checked_add(shift)?;
    let len = i32::try_from(digits.len()).ok()?;
    let mut out = if point >= len {
        format!("{digits}{}", "0".repeat((point - len) as usize))
    } else if point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else {
        let (head, tail) = digits.split_at(point as usize);
        format!("{head}.{tail}")
    };
    if out.contains('.') {
        out = out.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    let trimmed = out.trim_start_matches('0');
    let body = if trimmed.is_empty() || trimmed.starts_with('.') {
        format!("0{trimmed}")
    } else {
        trimmed.to_string()
    };
    Some(if negative && body != "0" {
        format!("-{body}")
    } else {
        body
    })
}
