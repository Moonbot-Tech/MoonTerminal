//! What a strategy sent to a core is stamped with: its format revision and its edit time.

use moonproto::{FieldValue, StrategyFields, StrategySchema, StrategySnapshot};

use crate::fields::zero_for_type;

/// Field name of the read-only «Дата последней правки» string, `yyyy-mm-dd hh:nn`.
pub const LAST_EDIT_DATE_FIELD: &str = "LastEditDate";

/// Until when a strategy is stopped: written by stop/start, which is state and not an edit.
const STOPPED_UNTIL_FIELD: &str = "PreventWorkingUntil";

/// One moment, in the two forms a strategy stores its last edit in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditTime {
    /// UTC Unix milliseconds: the header's `last_date`, which decides whose copy is newer.
    pub ms: u64,
    /// The core's wall-clock minute: the text of [`LAST_EDIT_DATE_FIELD`], which people read.
    pub minute: String,
}

/// Write the edit minute into an edited strategy, as MoonBot's own editor does.
///
/// The core derives this text from the header, then overwrites it with the text in the payload,
/// so an edit that leaves the old text in place keeps the old date (#1934).
///
/// Any field moves the date, order size, name and colours included. Stop/start does not, and
/// neither does an edit that leaves every value as it was. The core omits a field that holds its
/// schema default, so an absent field and its restated default are one value.
///
/// Args:
///     schema: The core's live strategy schema, or `None` before it has sent one.
///     before: The strategy's fields before the edit.
///     edited: The same strategy with the edit applied.
///     minute: [`EditTime::minute`] of the edit.
pub fn date_edit(
    schema: Option<&StrategySchema>,
    before: &StrategyFields,
    edited: &mut StrategySnapshot,
    minute: &str,
) {
    let held = |fields: &StrategyFields, name: &str| {
        fields.get(name).cloned().or_else(|| {
            let field = schema?.field(name)?;
            field
                .default_value
                .clone()
                .or_else(|| zero_for_type(field.type_id))
        })
    };
    let after = &edited.fields;
    let changed = before
        .iter()
        .chain(after.iter())
        .map(|(name, _)| -> &str { name })
        .filter(|name| ![LAST_EDIT_DATE_FIELD, STOPPED_UNTIL_FIELD].contains(name))
        .any(|name| held(before, name) != held(after, name));
    if changed {
        edited
            .fields
            .insert(LAST_EDIT_DATE_FIELD, FieldValue::String(minute.into()));
    }
}

/// The `strategy_ver` a strategy created or restored on this core is sent with: the revision the
/// core itself stamps, read off the strategies it already holds.
///
/// On the wire that number is Moonbot's strategy FORMAT version, not an edit counter — every live
/// strategy of a core carries the same one (12 on every core seen so far), and a snapshot sent
/// with `0` comes back stamped with it. That echo then differs from the desired revision, so
/// moonproto's resolution reads it as `Superseded` — "a newer revision won" — and never compares
/// the fields; the panel shows "another change sent first overwrote this one" for a create the
/// core actually accepted, and a create whose fields the core replaced with defaults is reported
/// the same way. Sent with the stamp, the echo matches the revision and resolves to `Confirmed`
/// or `Adjusted` on the fields, which is the message the user can act on.
///
/// The maximum is taken so a core holding strategies written by a newer Moonbot is not sent one
/// it would have to migrate. A core with no strategies yet has nothing to read the number from and
/// gets the current MoonBot strategy format. A lower number makes the core treat the new strategy
/// as a file written by an old Moonbot and convert it on arrival. That conversion reset a MoonShot's
/// `TriggerKeyBuy` to 0 on the first strategy pasted onto an empty core (#1286).
///
/// Every path that creates a strategy on a core stamps it here: the paste/copy batch and the
/// restore, and the desktop's automation create.
pub fn revision_stamp(full: &[StrategySnapshot]) -> i32 {
    full.iter()
        .map(|s| s.strategy_ver)
        .max()
        .unwrap_or(MOONBOT_STRATEGY_FORMAT)
}

/// The strategy format current Moonbot builds stamp on every strategy they hold and echo back.
///
/// Used only for a core that holds no strategy to read its own format from. The core restamps every
/// strategy it stores with its own format, and the echo carries that number, so the guess decides
/// only two things. Which old-format conversions run: none from 12 down, at worst the ones a newer
/// format adds on top. And how the panel resolves the create: on the fields when the core's format
/// is 12 — every core seen so far; as superseded by a newer revision when it is higher, which is
/// what every first strategy on an empty core got while this was sent as `0`; and only at the edit
/// deadline when it is lower, because moonproto then reads the echo as neither this revision nor a
/// newer one.
const MOONBOT_STRATEGY_FORMAT: i32 = 12;

#[cfg(test)]
mod tests;
