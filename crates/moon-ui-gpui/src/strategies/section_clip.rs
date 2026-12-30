//! Copy one settings section of a strategy and paste it onto other strategies (issue #543).
//!
//! The clipboard is MoonBot's own chapter text (`##Begin_Partial`), written and read by
//! [`moonbot_text`], so a section copied here pastes into MoonBot's strategy editor and a
//! «Copy Chapter» made there pastes here. A paste never sends anything by itself: it stages the
//! values as ordinary field drafts on the current selection, and the panel's Apply sends them
//! through the same edit path a typed value takes.

use super::sections::section_title_eq;
use super::tree::ops::moonbot_text;
use super::*;
use moon_strategy_ops::names::STRATEGY_NAME_FIELD;
use moon_strategy_ops::stamp::LAST_EDIT_DATE_FIELD;
use moon_ui::{MoonContextMenuWindowExt as _, MoonNotification};
use moonbot_text::PartialClip;

#[cfg(test)]
mod tests;

/// Fields a section paste never touches: they say WHICH strategy this is, not how it trades.
///
/// MoonBot's «Main» chapter carries the name and the kind, and its paste would rename the target
/// and switch its kind — never what "use these settings over there" means. The last-edit date is
/// the core's own stamp. A copy here does not write them either.
const IDENTITY_FIELDS: [&str; 3] = [STRATEGY_NAME_FIELD, "SignalType", LAST_EDIT_DATE_FIELD];

/// Whether `name` is one of [`IDENTITY_FIELDS`].
fn is_identity_field(name: &str) -> bool {
    IDENTITY_FIELDS
        .iter()
        .any(|identity| identity.eq_ignore_ascii_case(name))
}

/// What pasting one chapter clipboard onto one strategy would do, field by field.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct SectionPastePlan {
    /// Schema field name and the draft value to stage, for values that differ from the live one.
    pub stage: Vec<(String, String)>,
    /// Schema field names whose pasted value already equals the live one; a stale draft on such a
    /// field is dropped so the field ends up as pasted.
    pub same: Vec<String>,
    /// Clipboard field names this strategy cannot take: absent from its kind's schema, or a value
    /// that field cannot hold.
    pub skipped: Vec<String>,
}

/// Plan a chapter paste onto one strategy of the kind whose schema is `sections`.
///
/// A name is matched to the schema without regard to case, and the draft is keyed by the
/// schema's own spelling, the key the Apply path resolves it by.
///
/// Args:
///     clip: The parsed chapter clipboard.
///     sections: Every schema section of the destination strategy's kind.
///     current: What the field shows once its draft is gone — a still-open edit's value, else the
///         core's — so "already the same" means the paste changes nothing on screen.
///
/// Returns:
///     The plan; identity fields are left out of all three lists.
pub(super) fn plan_section_paste(
    clip: &PartialClip,
    sections: &[SchemaSection],
    current: impl Fn(&SchemaField) -> String,
) -> SectionPastePlan {
    let mut plan = SectionPastePlan::default();
    for (name, text) in &clip.fields {
        if is_identity_field(name) {
            continue;
        }
        let field = sections
            .iter()
            .flat_map(|section| &section.fields)
            .find(|field| field.name.eq_ignore_ascii_case(name));
        let draft = field.and_then(|field| {
            moonbot_text::draft_from_grid(field, text)
                .filter(|value| !draft_rejected(field, value))
                .map(|value| (field, value))
        });
        let Some((field, value)) = draft else {
            plan.skipped.push(name.clone());
            continue;
        };
        // Text is compared as written: `values_equal` folds case and bool synonyms, and a pasted
        // comment or formula that differs only in case is still a different value.
        // A combo or colour the core omitted reads back as "", while a copy writes it as the
        // zero of its type; both mean the same stored value.
        let mut shown = current(field);
        if shown.trim().is_empty() && !matches!(field.type_name.as_str(), "String" | "Bool") {
            shown = "0".to_string();
        }
        let same = if field.type_name == "String" {
            shown == value
        } else {
            values_equal(&shown, &value)
        };
        if same {
            plan.same.push(field.name.clone());
        } else {
            plan.stage.push((field.name.clone(), value));
        }
    }
    plan
}

/// Grow an existing chapter clipboard by one more section, MoonBot's «Add Chapter».
///
/// Args:
///     previous: The clipboard as it is now.
///     next: The section just copied.
///
/// Returns:
///     The joined clip, or `None` when `previous` already names that section. A field both name
///     keeps the earlier value, the one a paste would read first.
pub(super) fn append_section(previous: PartialClip, next: PartialClip) -> Option<PartialClip> {
    if previous
        .chapters
        .split(',')
        .any(|chapter| section_title_eq(chapter, &next.chapters))
    {
        return None;
    }
    let mut joined = previous;
    joined.chapters = format!("{}, {}", joined.chapters, next.chapters);
    for (name, value) in next.fields {
        if !joined
            .fields
            .iter()
            .any(|(seen, _)| seen.eq_ignore_ascii_case(&name))
        {
            joined.fields.push((name, value));
        }
    }
    Some(joined)
}

/// The outcome of a section copy or paste, reported once as a notification.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum SectionNote {
    /// The clipboard now holds this section alone.
    Copied { chapters: String, fields: usize },
    /// The section joined what the clipboard already held; `chapters` lists them all.
    Added { chapters: String },
    /// The clipboard already holds this section.
    AlreadyCopied { chapter: String },
    /// A section is copied from ONE strategy; the selection holds several.
    CopyNeedsOne,
    /// The section holds nothing but identity fields, so there is nothing to carry.
    NothingToCopy,
    /// Drafts were staged and wait for Apply.
    Staged {
        chapters: String,
        fields: usize,
        strategies: usize,
        skipped: usize,
    },
    /// Every pasted value already equals the live one.
    AlreadySame { chapters: String, skipped: usize },
    /// The clipboard holds no section text.
    NoSectionOnClipboard,
    /// A saved version is on view, and its panes are read-only.
    ReadOnlyVersion,
    /// No strategy is selected to receive the section.
    NoSelection,
    /// No selected strategy has a schema on its core, so no field can be matched.
    NoSchema,
}

impl SectionNote {
    /// The notification to push, worded from the active dictionary.
    fn notification(&self) -> MoonNotification {
        match self {
            Self::Copied { chapters, fields } => MoonNotification::success(
                t!("strat.section_note_copied", chapters = chapters, n = fields).to_string(),
            ),
            Self::Added { chapters } => MoonNotification::success(
                t!("strat.section_note_added", chapters = chapters).to_string(),
            ),
            Self::AlreadyCopied { chapter } => MoonNotification::info(
                t!("strat.section_note_already_copied", chapter = chapter).to_string(),
            ),
            Self::CopyNeedsOne => {
                MoonNotification::warning(t!("strat.section_note_copy_one").to_string())
            }
            Self::NothingToCopy => {
                MoonNotification::info(t!("strat.section_note_nothing_to_copy").to_string())
            }
            Self::Staged {
                chapters,
                fields,
                strategies,
                skipped: 0,
            } => MoonNotification::success(
                t!(
                    "strat.section_note_staged",
                    chapters = chapters,
                    n = fields,
                    strategies = strategies
                )
                .to_string(),
            ),
            Self::Staged {
                chapters,
                fields,
                strategies,
                skipped,
            } => MoonNotification::warning(
                t!(
                    "strat.section_note_staged_skipped",
                    chapters = chapters,
                    n = fields,
                    strategies = strategies,
                    skipped = skipped
                )
                .to_string(),
            ),
            Self::AlreadySame {
                chapters,
                skipped: 0,
            } => MoonNotification::info(
                t!("strat.section_note_same", chapters = chapters).to_string(),
            ),
            Self::AlreadySame { chapters, skipped } => MoonNotification::warning(
                t!(
                    "strat.section_note_same_skipped",
                    chapters = chapters,
                    skipped = skipped
                )
                .to_string(),
            ),
            Self::NoSectionOnClipboard => {
                MoonNotification::info(t!("strat.section_note_no_clip").to_string())
            }
            Self::ReadOnlyVersion => {
                MoonNotification::warning(t!("strat.section_note_version").to_string())
            }
            Self::NoSelection => {
                MoonNotification::info(t!("strat.section_note_no_selection").to_string())
            }
            Self::NoSchema => {
                MoonNotification::warning(t!("strat.section_note_no_schema").to_string())
            }
        }
    }

    /// Push the notification into `window`.
    pub(super) fn say(self, window: &mut Window, cx: &mut App) {
        window.push_notification(self.notification(), cx);
    }
}

/// The chapter clipboard on the system clipboard right now, if that is what it holds.
pub(super) fn clipboard_section(cx: &App) -> Option<PartialClip> {
    cx.read_from_clipboard()
        .and_then(|item| item.text())
        .as_deref()
        .and_then(moonbot_text::parse_partial)
}

impl StrategiesView {
    /// Copy one section of the single selected strategy to the clipboard as MoonBot's chapter text.
    ///
    /// The values are the ones the panel shows: an unsent draft over a pending edit over the
    /// core's value, or the saved version's value while a version is on view — copying from an
    /// old version is how a section is brought back from it without restoring the rest.
    ///
    /// Args:
    ///     section_ix: Index of the section in the selected strategy's kind schema.
    ///     append: `true` adds the section to a chapter clipboard already there («Add Chapter»);
    ///         with none there, it copies as a plain copy does.
    ///     cx: View context used to read the selection and write the clipboard.
    ///
    /// Returns:
    ///     The outcome to report.
    pub(super) fn copy_section(
        &mut self,
        section_ix: usize,
        append: bool,
        cx: &mut Context<Self>,
    ) -> SectionNote {
        let copied = {
            let store = self.backend.read(cx).session.store();
            let rows = multi_row_pairs_shared(self, store);
            // The section list is built from the PRIMARY selection's kind, so the one row copied
            // from must be that strategy, or `section_ix` would index another kind's sections.
            let [(key, row)] = rows.as_slice() else {
                return SectionNote::CopyNeedsOne;
            };
            if selected_key(self) != Some(*key) {
                return SectionNote::CopyNeedsOne;
            }
            let Some(section) =
                selected_sections(self, store).and_then(|sections| sections.get(section_ix))
            else {
                return SectionNote::NothingToCopy;
            };
            let pending = store.core(key.0).and_then(|data| data.strategy_edit(key.1));
            let fields: Vec<(String, String)> = section
                .fields
                .iter()
                .filter(|field| !is_identity_field(&field.name))
                .map(|field| {
                    // A draft the core would refuse (an erased number, `abc`) is half-typed,
                    // not a value: the copy takes what the field holds without it.
                    let value = if self.viewing_version() {
                        field_value(row, field)
                    } else {
                        let shown = edited_field_value(self, *key, row, field, pending);
                        if draft_rejected(field, &shown) {
                            pending_field_value(pending, row, field)
                                .unwrap_or_else(|| field_value(row, field))
                        } else {
                            shown
                        }
                    };
                    (field.name.clone(), moonbot_text::grid_text(field, &value))
                })
                .collect();
            PartialClip {
                chapters: section.title.clone(),
                fields,
            }
        };
        if copied.fields.is_empty() {
            return SectionNote::NothingToCopy;
        }
        let (clip, note) = match clipboard_section(cx).filter(|_| append) {
            Some(previous) => {
                let chapter = copied.chapters.clone();
                match append_section(previous, copied) {
                    Some(joined) => {
                        let note = SectionNote::Added {
                            chapters: joined.chapters.clone(),
                        };
                        (joined, note)
                    }
                    None => return SectionNote::AlreadyCopied { chapter },
                }
            }
            None => {
                let note = SectionNote::Copied {
                    chapters: copied.chapters.clone(),
                    fields: copied.fields.len(),
                };
                (copied, note)
            }
        };
        cx.write_to_clipboard(ClipboardItem::new_string(moonbot_text::write_partial(
            &clip,
        )));
        note
    }

    /// Paste the chapter clipboard onto every selected strategy as field drafts.
    ///
    /// Each strategy is planned against its OWN kind and live values, so a multi-selection of
    /// different kinds takes the fields each one has. Nothing is sent: the drafts wait for the
    /// panel's Apply like typed values, which is also where the core confirms them.
    ///
    /// Args:
    ///     cx: View context used to read the clipboard, the selection and the store.
    ///
    /// Returns:
    ///     The outcome to report.
    pub(super) fn paste_section(&mut self, cx: &mut Context<Self>) -> SectionNote {
        let Some(clip) = clipboard_section(cx) else {
            return SectionNote::NoSectionOnClipboard;
        };
        if self.viewing_version() {
            return SectionNote::ReadOnlyVersion;
        }
        let keys = selected_keys(self);
        if keys.is_empty() {
            return SectionNote::NoSelection;
        }
        let plans: Vec<(Key, SectionPastePlan)> = {
            let store = self.backend.read(cx).session.store();
            keys.iter()
                .filter_map(|&(core, id)| {
                    let live = row(store, core, id)?;
                    let sections = kind_sections(store, core, live.kind_ordinal)?;
                    let pending = store.core(core).and_then(|data| data.strategy_edit(id));
                    let plan = plan_section_paste(&clip, sections, |field| {
                        pending_field_value(pending, live, field)
                            .unwrap_or_else(|| field_value(live, field))
                    });
                    Some(((core, id), plan))
                })
                .collect()
        };
        if plans.is_empty() {
            return SectionNote::NoSchema;
        }
        let mut staged_names: HashSet<String> = HashSet::new();
        let mut skipped_names: HashSet<String> = HashSet::new();
        let mut strategies = 0usize;
        let mut cleared = false;
        for ((core, id), plan) in plans {
            for name in plan.same {
                cleared |= self.field_edits.remove(&(core, id, name)).is_some();
            }
            if !plan.stage.is_empty() {
                strategies += 1;
            }
            for (name, value) in plan.stage {
                staged_names.insert(name.clone());
                self.field_edits.insert((core, id, name), value);
            }
            skipped_names.extend(plan.skipped.into_iter().map(|name| name.to_lowercase()));
        }
        if strategies > 0 || cleared {
            // Retained inputs still hold the text they had; a fresh one reads the new draft.
            self.clear_field_editor_cache();
            cx.notify();
        }
        log::info!(
            "section paste '{}': {} fields staged on {strategies} strategies, {} skipped",
            clip.chapters,
            staged_names.len(),
            skipped_names.len()
        );
        if strategies == 0 {
            return SectionNote::AlreadySame {
                chapters: clip.chapters,
                skipped: skipped_names.len(),
            };
        }
        SectionNote::Staged {
            chapters: clip.chapters,
            fields: staged_names.len(),
            strategies,
            skipped: skipped_names.len(),
        }
    }

    /// Open the copy / add / paste menu of one row of the section list.
    ///
    /// Every row is always listed; one that cannot act says why beside it, as the tree's own
    /// menu does, so the operator never wonders whether the feature exists.
    ///
    /// Args:
    ///     section_ix: Index of the right-clicked section in the selected kind's schema.
    ///     position: Where the menu opens.
    ///     window: Window that hosts the menu.
    ///     cx: View context used to resolve availability and build the callbacks.
    pub(super) fn open_section_menu(
        &mut self,
        section_ix: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity();
        let copy_one = {
            let store = self.backend.read(cx).session.store();
            let rows = multi_row_pairs_shared(self, store);
            rows.len() == 1 && selected_key(self) == Some(rows[0].0)
        };
        let copy_item = |key: &'static str, label: &'static str, append: bool| {
            let view = view.clone();
            let mut item = MoonMenuItem::with_key(key, t!(label).to_string()).disabled(!copy_one);
            if !copy_one {
                item = item.right_label(t!("strat.section_reason_copy_one").to_string());
            }
            item.on_click(move |_, window, app| {
                window.close_context_menu(app);
                let note = view.update(app, |this, cx| this.copy_section(section_ix, append, cx));
                note.say(window, app);
            })
        };
        let clip = clipboard_section(cx);
        let paste_label = match &clip {
            Some(clip) => {
                t!("strat.section_menu_paste_named", chapters = clip.chapters).to_string()
            }
            None => t!("strat.section_menu_paste").to_string(),
        };
        let paste_block = if clip.is_none() {
            Some("strat.section_reason_no_clip")
        } else if self.viewing_version() {
            Some("strat.section_reason_version")
        } else {
            None
        };
        let mut paste =
            MoonMenuItem::with_key("section-paste", paste_label).disabled(paste_block.is_some());
        if let Some(reason) = paste_block {
            paste = paste.right_label(t!(reason).to_string());
        }
        paste = paste.on_click({
            let view = view.clone();
            move |_, window, app| {
                window.close_context_menu(app);
                let note = view.update(app, |this, cx| this.paste_section(cx));
                note.say(window, app);
            }
        });
        let items = vec![
            copy_item("section-copy", "strat.section_menu_copy", false),
            copy_item("section-add", "strat.section_menu_add", true),
            MoonMenuItem::separator(),
            paste,
        ];
        window.open_fitted_moon_context_menu(
            cx,
            "strat-section-menu",
            position,
            items,
            SECTION_MENU_MIN_WIDTH,
            SECTION_MENU_MAX_WIDTH,
        );
    }
}

/// Narrowest the section menu may lay out, in UI pixels before scaling.
const SECTION_MENU_MIN_WIDTH: f32 = 200.0;
/// Widest the section menu may grow, so a long chapter list in the paste row is elided.
const SECTION_MENU_MAX_WIDTH: f32 = 560.0;
