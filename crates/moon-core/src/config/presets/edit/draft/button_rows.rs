//! Only an accepted edit materializes the fallback. History keeps the source section verbatim.

use super::{Area, Frame, Landing, Library};
use crate::config::presets::{
    library::{LibraryId, LibraryIssue},
    sections::{
        bars::{BarId, BarsSection, Item},
        blocks::BlockEntry,
    },
};
use crate::config::{
    LiteCfg,
    presets::{
        SectionCodec, Sections,
        edit::{
            Draft, EditOp, Refusal, Source,
            bars::{self as edit, BarOp},
        },
        ids::BlockKind,
        sections::{
            bars::{self, PlaceId},
            lite::{LITE, LiteSectionPayload},
        },
    },
};
use serde::Deserialize;
use std::collections::BTreeSet;

/// Window state is supplied again on resume and must never leak into an exported preset.
#[derive(Clone, Debug, Default)]
pub(super) struct Defaults {
    fallback: Option<LiteCfg>,
    visible: Option<fn(&str) -> bool>,
}

impl Draft {
    /// A palette click, a targeted drop and the generic duplicate action must all issue
    /// the row and its dock slot together. Moving an existing panel keeps its row intact.
    pub(super) fn panel_gesture(&self, op: &EditOp) -> Option<EditOp> {
        let button = match op {
            EditOp::PlaceButton { source, .. } => BarOp::CreatePanel {
                name: self.issue_button_panel(),
                source: Some(source.clone()),
            },
            EditOp::Add(BlockKind::Buttons)
            | EditOp::Place {
                source: Source::New(BlockKind::Buttons),
                ..
            } => BarOp::CreatePanel {
                name: self.issue_button_panel(),
                source: None,
            },
            EditOp::Duplicate(source)
            | EditOp::Place {
                source: Source::Copy(source),
                ..
            } if bars::panel_name(source) => BarOp::DuplicatePanel {
                source: source.clone(),
                name: self.issue_button_panel(),
            },
            EditOp::Remove(name) if bars::panel_name(name) => BarOp::RemovePanel(name.clone()),
            _ => return None,
        };
        Some(EditOp::Bars(button))
    }

    /// Bind the application's existing Lite registry once, both on entry and after restoring history.
    pub fn bind_bar_defaults(&mut self, fallback: Option<LiteCfg>, visible: fn(&str) -> bool) {
        self.bar_defaults = Defaults {
            fallback,
            visible: Some(visible),
        };
    }

    /// Recover the last removed sell strip from the active history branch. A redo or an
    /// abandoned gesture cannot donate its count. A first-time addition keeps the factory count.
    pub fn shelf_source(&self, control: bars::ControlKey) -> edit::Source {
        use bars::controls::SELLS;
        if control != SELLS {
            return edit::Source::Add(control);
        }
        let key = bars::for_mode(self.preset().mode).key();
        let mut lite = self.section(LITE.key());
        for delta in self.journal.undo.iter().rev() {
            if let Some(value) = delta.put.get(LITE.key()) {
                lite = Some(value);
            } else if delta.remove.contains(LITE.key()) {
                lite = None;
            }
            let previous = delta.put.get(key);
            if previous.is_none() && !delta.remove.contains(key) {
                continue;
            }
            let rows = if let Some(value) = previous.filter(|v| !bars::is_marker(key, v)) {
                let Ok(rows) = BarsSection::deserialize(value) else {
                    break;
                };
                rows
            } else {
                let policy = lite.and_then(|v| LiteSectionPayload::deserialize(v).ok());
                let cfg = policy
                    .as_ref()
                    .map(|p| &p.cfg)
                    .or(self.bar_defaults.fallback.as_ref());
                bars::from_lite(cfg, &|k| {
                    self.bar_defaults.visible.is_some_and(|visible| visible(k))
                })
            };
            let Some((_, item)) = rows.items().find(|(_, item)| item.key() == SELLS) else {
                continue;
            };
            return edit::Source::Return(item.clone());
        }
        edit::Source::Add(control)
    }

    /// A peer can remove a link without rewriting this draft's undo history. Projections
    /// keyed by the raw section must account for that external change as well.
    pub fn removed_definitions(&self) -> &BTreeSet<LibraryId> {
        &self.journal.missing
    }

    /// Keep a peer's removed definitions in history but never expose them as active placements.
    pub fn filter_buttons(&self, rows: &mut BarsSection) {
        if !self.journal.missing.is_empty() {
            for items in rows.0.values_mut() {
                items.retain(|item| {
                    item.library_id()
                        .is_none_or(|id| !self.journal.missing.contains(&id))
                });
            }
        }
    }

    /// The preview and commit use the same positions, even when the editor opened on Lite.
    fn rows_for_edit(&self, sections: &Sections) -> Result<BarsSection, Refusal> {
        let defaults = &self.bar_defaults;
        // A legacy detached panel is absent from the editable projection but its
        // original row must survive a change in another strip.
        let panels = if self.view.windows.is_none()
            && self
                .journal
                .detached
                .iter()
                .any(|name| bars::panel_name(name))
        {
            bars::dock_panels(sections, self.preset().mode).map_err(|_| Refusal::Invalid)?
        } else {
            self.view.panel_names()
        };
        let mut current = bars::for_panels(
            sections,
            self.preset().mode,
            defaults.fallback.as_ref(),
            &|key| defaults.visible.is_some_and(|visible| visible(key)),
            &panels,
        )
        .map_err(|_| Refusal::Invalid)?;
        self.filter_buttons(&mut current.rows);
        Ok(current.rows)
    }

    /// An own button card has no id until admission. The placement and all constraints on
    /// its slot are independent of that id, so no provisional UUID is needed for a preview.
    pub(super) fn button_slot(
        &self,
        source: &Source,
        row: &BarId,
        index: usize,
        area: Area,
    ) -> Result<Landing, Refusal> {
        match source {
            Source::Library(BlockKind::Button, _) | Source::New(BlockKind::Button) => {}
            Source::Existing(name)
                if crate::config::presets::ids::kind_of(name) == Some(BlockKind::Button)
                    && self
                        .view
                        .blocks
                        .entries
                        .get(name)
                        .and_then(BlockEntry::library_id)
                        .is_some() => {}
            _ => return Err(Refusal::Invalid),
        }
        let rows = self.rows_for_edit(&self.journal.current.sections)?;
        let list = rows
            .row(row)
            .ok_or(Refusal::Bars(bars::Refusal::MissingRow))?;
        let reject = if !area.valid() || index > list.len() {
            Some(bars::Refusal::InvalidPlace)
        } else if *row == BarId::Detects {
            Some(bars::Refusal::DetectsGearOnly)
        } else if *row == BarId::Header && index < 3 {
            Some(bars::Refusal::ModeAndPresetFirst)
        } else if *row == BarId::Header && index == list.len() {
            Some(bars::Refusal::WindowButtonsLast)
        } else {
            None
        };
        if let Some(why) = reject {
            return Err(Refusal::Bars(why));
        }
        rows.check_room(1).map_err(Refusal::Bars)?;
        let place = rows
            .issue(bars::OWN_BUTTON, self.journal.seed)
            .map_err(Refusal::Bars)?;
        Ok(Landing {
            name: place.0,
            rect: [0., 0., area.size[0], area.size[1]],
            tab: None,
        })
    }

    /// Normalize a dock or library card into a typed row edit. The prospective frame owns any
    /// provisional definition until all layout and journal checks have passed.
    pub(super) fn button_to_row(
        &self,
        source: &Source,
        row: &BarId,
        index: usize,
        frame: &mut Frame,
        library: &Library,
    ) -> Result<BarOp, Refusal> {
        let id = match source {
            Source::Existing(name)
                if crate::config::presets::ids::kind_of(name) == Some(BlockKind::Button) =>
            {
                self.view
                    .blocks
                    .entries
                    .get(name)
                    .and_then(BlockEntry::library_id)
                    .ok_or(Refusal::Invalid)?
            }
            Source::Library(BlockKind::Button, _) | Source::New(BlockKind::Button) => {
                let mut entry = BlockEntry::default();
                frame
                    .identity
                    .library
                    .place(library, BlockKind::Button, source, &mut entry)
                    .map_err(Refusal::library)?;
                entry.library_id().ok_or(Refusal::Invalid)?
            }
            _ => return Err(Refusal::Invalid),
        };
        Ok(BarOp::Place {
            source: edit::Source::Button(id),
            row: row.clone(),
            index,
        })
    }

    /// Move the linked command out of its row before committing the ordinary block placement.
    pub(super) fn button_to_block(
        &self,
        place: &PlaceId,
        target: &crate::config::presets::edit::Target,
        frame: &mut Frame,
    ) -> Result<EditOp, Refusal> {
        let sections = &self.journal.current.sections;
        let rows = self.rows_for_edit(sections)?;
        let id = rows
            .find(place)
            .and_then(|(_, item)| item.library_id())
            .ok_or(Refusal::Invalid)?;
        self.edit_rows(sections, &BarOp::Remove(place.clone()), Some(frame), None)?;
        Ok(EditOp::Place {
            source: Source::Library(BlockKind::Button, id),
            target: target.clone(),
        })
    }

    /// Read directly from the current frame. A pointer preview needs only the validated change,
    /// so defer the output encoding until a commit or a dock operation. A new panel
    /// does not yet appear in the dock, so reconcile the resulting list only after placement.
    pub(super) fn edit_rows(
        &self,
        sections: &Sections,
        op: &BarOp,
        write: Option<&mut Frame>,
        live: Option<&Library>,
    ) -> Result<Option<PlaceId>, Refusal> {
        let mode = self.preset().mode;
        let key = bars::for_mode(mode).key();
        let fallback = self.bar_defaults.fallback.as_ref();
        let lite = sections
            .get(LITE.key())
            .map(LiteSectionPayload::deserialize)
            .transpose()
            .map_err(|_| Refusal::Invalid)?;
        let cfg = lite.as_ref().map(|settings| &settings.cfg).or(fallback);
        let known = self.bar_defaults.visible.is_some() || !cfg.is_some_and(|cfg| cfg.on);
        if !known && sections.get(key).is_none_or(|v| bars::is_marker(key, v)) {
            return Err(Refusal::Invalid);
        }
        let current = self.rows_for_edit(sections)?;
        let (mut rows, place) =
            edit::apply_owned(current, op, self.journal.seed).map_err(Refusal::Bars)?;
        let Some(output) = write else {
            return Ok(place);
        };
        if let Some(live) = live {
            update_links(output, live, op, &mut rows, place.as_ref())?;
        }
        let value = if known {
            let visible = |key| {
                self.bar_defaults
                    .visible
                    .is_some_and(|default| default(key))
            };
            bars::collapse(&rows, &bars::from_lite(cfg, &visible))
        } else {
            serde_json::to_value(rows).map_err(|_| Refusal::Invalid)?
        };
        output.sections.insert(key.into(), value);
        Ok(place)
    }
}

/// Validate fresh references at admission, including a return from a stale shelf. A direct
/// Duplicate forks the button definition. Duplicating a panel preserves its shared links.
fn update_links(
    output: &mut Frame,
    live: &Library,
    op: &BarOp,
    rows: &mut BarsSection,
    place: Option<&PlaceId>,
) -> Result<(), Refusal> {
    let source = match op {
        BarOp::Place { source, .. }
        | BarOp::CreatePanel {
            source: Some(source),
            ..
        } => source,
        _ => return Ok(()),
    };
    let Some(place) = place else { return Ok(()) };
    let Some((_, member)) = rows.find(place) else {
        return Err(Refusal::Invalid);
    };
    let Some(id) = member.library_id() else {
        return Ok(());
    };
    if output
        .identity
        .library
        .get(live, id)
        .map(|item| item.kind())
        != Some(BlockKind::Button)
    {
        return Err(Refusal::Library(LibraryIssue::Missing));
    }
    if let edit::Source::Duplicate(original) = source {
        let mut entry = BlockEntry::default();
        entry
            .link(BlockKind::Button, id)
            .map_err(|_| Refusal::Invalid)?;
        output
            .identity
            .library
            .place(
                live,
                BlockKind::Button,
                &Source::Copy(original.0.clone()),
                &mut entry,
            )
            .map_err(Refusal::library)?;
        let item = rows
            .0
            .values_mut()
            .flatten()
            .find(|item| item.place() == place);
        let Some(Item::Button { library, .. }) = item else {
            return Err(Refusal::Invalid);
        };
        *library = entry.library_id().ok_or(Refusal::Invalid)?;
    }
    Ok(())
}
