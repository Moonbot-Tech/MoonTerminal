//! The Mini App's strategy editor: the settings of one strategy, or the shared settings of a
//! selection on one core, laid out in the core schema's sections, and the save that sends them.
//!
//! The read and the check are built from the same `CoreData` the terminal's Strategies window
//! reads: the schema's sections for the strategy's kind, the row's formatted values, and an
//! open edit's sent values while the core has not resolved it. The save goes through the owner
//! command `control::strategy_edit`, which sends `SessionManager::edit_strategies`, the
//! terminal's own Apply, so the core replays its guards
//! and every terminal sees the edit. A strategy changed since the page read it (its
//! `last_edit_ms` moved) refuses the whole save rather than overwriting what the page never saw.

use moon_core::config::telegram_access::TelegramReportAccess;
use moon_core::feed::{SchemaField, SchemaFieldUi, StrategyRow};
use moon_core::session::store::CoreData;
use moon_core::telegram::web::MiniAppApiError;
use moon_core::telegram::web::dto::{
    StrategyEditErrorDto, StrategyEditResultDto, StrategyFieldControlDto, StrategyFieldDto,
    StrategyParamsDto, StrategySectionDto, StrategyTargetDto,
};

use super::{mini_access, mini_owner, visible_cores};
use crate::TgHost;
use crate::control::{self, Refusal};

/// The control the terminal's editor draws for `field` (`strategies::logic::field_control`):
/// a combo the core sent no list for stays free text. The terminal also forces `SoundKind` into a
/// list built from its own sounds folder; a host has no such folder, so that field follows the
/// core's schema here like any other.
fn control_of(field: &SchemaField) -> StrategyFieldControlDto {
    match field.ui {
        SchemaFieldUi::Checkbox => StrategyFieldControlDto::Check,
        SchemaFieldUi::Color => StrategyFieldControlDto::Color,
        SchemaFieldUi::Combo if !field.picklist.is_empty() => StrategyFieldControlDto::Pick,
        _ => StrategyFieldControlDto::Text,
    }
}

/// The open edit of `id` that still waits for the core. A timed-out one is left out: the core
/// never confirmed it, so its sent values are not what the strategy holds.
fn waiting_edit(data: &CoreData, id: u64) -> Option<&moon_core::feed::StrategyEditRow> {
    data.strategy_edit(id)
        .filter(|edit| edit.phase == moon_core::feed::StrategyEditPhase::Pending)
}

/// The text a strategy shows for `field`: the value of its open edit while the core is still
/// resolving it, else its stored value, else the schema default.
///
/// Returns:
///     `(text, from_default)`; a field with no stored value and no default is empty text.
fn field_text(data: &CoreData, row: &StrategyRow, field: &SchemaField) -> (String, bool) {
    let sent = waiting_edit(data, row.id).and_then(|edit| {
        edit.fields
            .iter()
            .rfind(|(name, _)| *name == field.name)
            .map(|(_, text)| text.clone())
    });
    if let Some(text) = sent {
        return (text, false);
    }
    match row.fields.iter().rfind(|(name, _)| *name == field.name) {
        Some((_, text)) => (text.clone(), false),
        None => (field.default.clone().unwrap_or_default(), true),
    }
}

/// The schema sections of kind `ordinal` on this core, `None` without a schema or that kind.
fn kind_sections(data: &CoreData, ordinal: u8) -> Option<&[moon_core::feed::SchemaSection]> {
    data.schema
        .as_ref()?
        .kinds
        .iter()
        .find(|kind| kind.ordinal == ordinal)
        .map(|kind| kind.sections.as_slice())
}

/// The schema field `name` of kind `ordinal`, matched exactly as a draft is keyed.
fn kind_field<'a>(data: &'a CoreData, ordinal: u8, name: &str) -> Option<&'a SchemaField> {
    kind_sections(data, ordinal)?
        .iter()
        .flat_map(|section| &section.fields)
        .find(|field| field.name == name)
}

/// A name is an individual identity, never a shared setting, even within one kind.
fn editable_in_selection(name: &str, count: usize) -> bool {
    count == 1 || name != "StrategyName"
}

/// Build the editor of `ids` on one core.
///
/// The first strategy's kind gives the sections and their order; a setting appears only when
/// every selected strategy's kind has it, so a group save never names a setting one of them
/// lacks. A setting whose texts differ carries no value (`mixed`).
///
/// Args:
///     data: The core's store entry.
///     core: Core id.
///     core_name: Display name.
///     ids: Strategy ids in the page's order.
///     can_edit: Whether the asking chat may save.
///
/// Returns:
///     `None` when any id is not in the core's list.
pub(super) fn build_params(
    data: &CoreData,
    core: u64,
    core_name: &str,
    ids: &[u64],
    can_edit: bool,
) -> Option<StrategyParamsDto> {
    let rows: Vec<&StrategyRow> = ids
        .iter()
        .map(|id| data.strategies.iter().find(|row| row.id == *id))
        .collect::<Option<_>>()?;
    let first = rows.first()?;
    let targets = rows
        .iter()
        .map(|row| StrategyTargetDto {
            id: row.id,
            name: row.name.clone(),
            kind: row.kind.clone(),
            // Shown under the editor's title and never sent back, so it is the core's own
            // spelling. Re-encoding it through the decoder would print a path MoonProto rejects
            // (`A//B`) quoted, as a folder name the core never wrote; the tree labels that same
            // one folder with this raw text.
            path: row.folder_path.clone(),
            checked: row.checked,
            active: row.active,
            revision: row.last_edit_ms,
            pending: waiting_edit(data, row.id).is_some(),
        })
        .collect();
    let all_kinds: Option<Vec<&[moon_core::feed::SchemaSection]>> = rows
        .iter()
        .map(|row| kind_sections(data, row.kind_ordinal))
        .collect();
    let Some(kinds) = all_kinds else {
        return Some(StrategyParamsDto {
            core,
            core_name: core_name.to_string(),
            can_edit,
            schema: false,
            targets,
            sections: Vec::new(),
        });
    };
    let in_every_kind = |name: &str| {
        kinds.iter().all(|sections| {
            sections
                .iter()
                .any(|section| section.fields.iter().any(|field| field.name == name))
        })
    };
    let sections = kinds[0]
        .iter()
        .filter_map(|section| {
            let fields: Vec<StrategyFieldDto> = section
                .fields
                .iter()
                .filter(|field| {
                    editable_in_selection(&field.name, rows.len()) && in_every_kind(&field.name)
                })
                .map(|field| {
                    let (text, mut default) = field_text(data, first, field);
                    let mut values = Vec::new();
                    for (i, row) in rows.iter().enumerate().skip(1) {
                        let (other, other_default) = field_text(data, row, field);
                        default &= other_default;
                        if values.is_empty() && other != text {
                            values.resize(i, text.clone());
                        }
                        if !values.is_empty() {
                            values.push(other);
                        }
                    }
                    let control = control_of(field);
                    StrategyFieldDto {
                        name: field.name.clone(),
                        type_name: field.type_name.clone(),
                        control,
                        choices: if control == StrategyFieldControlDto::Pick {
                            field.picklist.clone()
                        } else {
                            Vec::new()
                        },
                        value: values.is_empty().then_some(text),
                        values,
                        default,
                    }
                })
                .collect();
            (!fields.is_empty()).then(|| StrategySectionDto {
                title: section.title.clone(),
                fields,
            })
        })
        .collect();
    Some(StrategyParamsDto {
        core,
        core_name: core_name.to_string(),
        can_edit,
        schema: true,
        targets,
        sections,
    })
}

/// Check a save against the core's current list and schema.
///
/// Args:
///     data: The core's store entry.
///     targets: `(strategy id, revision the page read)`.
///     fields: `(setting name, text)` to set on every target.
///
/// Returns:
///     The edits to send, one entry per strategy, or the refusal: `NotFound` for a strategy no
///     longer listed, `Stale` naming every strategy whose revision moved, `Invalid` naming every
///     setting a target's kind lacks or whose free text is not a value of its type. A core
///     without a schema cannot be judged, and its save is `Invalid`.
pub(super) fn check_edit(
    data: &CoreData,
    targets: &[(u64, i64)],
    fields: &[(String, String)],
) -> Result<Vec<(u64, Vec<(String, String)>)>, StrategyEditResultDto> {
    let refuse = |error, stale: Vec<String>, invalid: Vec<String>| StrategyEditResultDto {
        ok: false,
        error: Some(error),
        stale,
        invalid,
    };
    let mut rows = Vec::with_capacity(targets.len());
    for (id, _) in targets {
        match data.strategies.iter().find(|row| row.id == *id) {
            Some(row) => rows.push(row),
            None => {
                return Err(refuse(
                    StrategyEditErrorDto::NotFound,
                    Vec::new(),
                    Vec::new(),
                ));
            }
        }
    }
    let stale: Vec<String> = targets
        .iter()
        .zip(&rows)
        .filter(|((_, revision), row)| row.last_edit_ms != *revision)
        .map(|((id, _), _)| id.to_string())
        .collect();
    if !stale.is_empty() {
        return Err(refuse(StrategyEditErrorDto::Stale, stale, Vec::new()));
    }
    let invalid: Vec<String> = fields
        .iter()
        .filter(|(name, text)| {
            if !editable_in_selection(name, rows.len()) {
                return true;
            }
            rows.iter()
                .any(|row| match kind_field(data, row.kind_ordinal, name) {
                    None => true,
                    Some(field) => {
                        control_of(field) == StrategyFieldControlDto::Text
                            && !moon_core::feed::field_text_is_valid(&field.type_name, text)
                    }
                })
        })
        .map(|(name, _)| name.clone())
        .collect();
    if !invalid.is_empty() {
        return Err(refuse(StrategyEditErrorDto::Invalid, Vec::new(), invalid));
    }
    Ok(rows.iter().map(|row| (row.id, fields.to_vec())).collect())
}

/// `POST /api/strategy/params`: the editor of `ids` on a core this chat sees.
///
/// Returns:
///     `NotFound` for a core the chat does not see or a strategy the core does not list.
///     `Rejected` without a grant.
pub(super) fn mini_strategy_params(
    host: &mut dyn TgHost,
    chat_id: i64,
    core: u64,
    ids: &[u64],
) -> Result<StrategyParamsDto, MiniAppApiError> {
    let access = mini_access(host, chat_id).ok_or(MiniAppApiError::Rejected)?;
    let can_edit = matches!(access, TelegramReportAccess::Owner);
    let (_, core_name, _) = visible_cores(host, &access)
        .into_iter()
        .find(|(id, ..)| *id == core)
        .ok_or(MiniAppApiError::NotFound)?;
    let data = host
        .session()
        .store()
        .core(core)
        .ok_or(MiniAppApiError::NotFound)?;
    build_params(data, core, &core_name, ids, can_edit).ok_or(MiniAppApiError::NotFound)
}

/// `POST /api/strategy/edit`: send the settings to every target through the terminal's Apply.
///
/// Returns:
///     `ok` once the edit is queued for the core; a refusal sends nothing. `Err` is only the
///     owner gate.
pub(super) fn mini_strategy_edit(
    host: &mut dyn TgHost,
    chat_id: i64,
    core: u64,
    targets: &[(u64, i64)],
    fields: &[(String, String)],
) -> Result<StrategyEditResultDto, MiniAppApiError> {
    mini_owner(host, chat_id)?;
    let result = edit_on_core(host, chat_id, core, targets, fields);
    let outcome = match result.error {
        None => "sent",
        Some(StrategyEditErrorDto::NotFound) => "not found",
        Some(StrategyEditErrorDto::Offline) => "offline",
        Some(StrategyEditErrorDto::Unavailable) => "unavailable",
        Some(StrategyEditErrorDto::Stale) => "stale",
        Some(StrategyEditErrorDto::Invalid) => "invalid",
    };
    // Counts only: a value may be a coin list or a formula the log has no business keeping.
    log::info!(
        "mini app strategy edit: core={core} strategies={} fields={} -> {outcome}",
        targets.len(),
        fields.len()
    );
    Ok(result)
}

/// The owner's save after the gate: the core, its connection, the check, then the send through
/// the shared owner command (`control::strategy_edit`), where every command to a core lives.
fn edit_on_core(
    host: &mut dyn TgHost,
    chat_id: i64,
    core: u64,
    targets: &[(u64, i64)],
    fields: &[(String, String)],
) -> StrategyEditResultDto {
    let miss = |error| StrategyEditResultDto {
        ok: false,
        error: Some(error),
        ..Default::default()
    };
    let edits = {
        let Some(data) = host.session().store().core(core) else {
            return miss(StrategyEditErrorDto::NotFound);
        };
        if !host.session().core_run_state(core).online {
            return miss(StrategyEditErrorDto::Offline);
        }
        match check_edit(data, targets, fields) {
            Ok(edits) => edits,
            Err(refusal) => return refusal,
        }
    };
    match control::strategy_edit(host, chat_id, core, edits) {
        Ok(()) => StrategyEditResultDto {
            ok: true,
            ..Default::default()
        },
        // The owner gate already passed above; a core the owner does not see is not there.
        Err(Refusal::NotFound | Refusal::NotOwner) => miss(StrategyEditErrorDto::NotFound),
        Err(Refusal::Offline) => miss(StrategyEditErrorDto::Offline),
        // The send itself refused; the other refusals belong to other commands.
        Err(Refusal::Unavailable | Refusal::NotReady | Refusal::NoList | Refusal::LightStation) => {
            miss(StrategyEditErrorDto::Unavailable)
        }
    }
}

#[cfg(test)]
mod tests;
