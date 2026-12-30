//! File-backed user definitions. No external identifier ever becomes a relative path.

use super::drafts::KeptDraft;
use super::library::{Library, Transfer};
use super::{
    MAX_PRESET_BYTES, Preset, PresetError, PresetId, PresetMode, PresetName, PresetState, Sections,
    mode_default, parse_preset, to_export_json, to_json,
};
use crate::config::{paths, toml_io};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// Keep storage errors separate from version mismatches in the picker.
fn invalid(error: impl std::fmt::Display) -> PresetError {
    PresetError::Malformed(error.to_string())
}

/// Every catalogue entry must fit on one line, independent of how it arrived.
fn valid_name(name: &str) -> Result<&str, PresetError> {
    let trimmed = name.trim();
    if !super::sections::valid_identifier(name) || name.chars().count() > 64 {
        return Err(invalid("invalid preset name"));
    }
    Ok(trimmed)
}

/// Read at most one byte past the wire limit, even if a selected file grows during the read.
pub fn read(path: &Path) -> Result<Preset, PresetError> {
    read_import(path).map(|(preset, _)| preset)
}

/// Return the affected instance names separately so the transfer flags expire at import.
pub fn read_import(path: &Path) -> Result<(Preset, Vec<String>), PresetError> {
    let (mut preset, _, mut widened) = read_local(path)?;
    super::format::sanitize_import(&mut preset);
    if Library::has_links(&preset) {
        Library::check_import(&mut preset, &mut widened)?;
    }
    Ok((preset, widened))
}

/// Preserve local references when restoring or comparing the profile's own files.
fn read_local(path: &Path) -> Result<(Preset, u32, Vec<String>), PresetError> {
    let mut text = String::new();
    fs::File::open(path)
        .map_err(invalid)?
        .take(MAX_PRESET_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(invalid)?;
    let (preset, version, widened) = super::format::parse_user_file(&text)?;
    let PresetName::Text(name) = &preset.name else {
        return Err(invalid("expected a plain name"));
    };
    valid_name(name)?;
    Ok((preset, version, widened))
}

/// Local files are addressed only by canonical, application-generated IDs.
pub fn file(root: &Path, id: &PresetId) -> Result<PathBuf, PresetError> {
    let uuid =
        id.0.strip_prefix("user.")
            .and_then(|s| uuid::Uuid::parse_str(s).ok())
            .filter(|u| PresetId::user(u) == *id)
            .ok_or_else(|| invalid("invalid local identity"))?;
    Ok(paths::user_preset_file(root, uuid))
}

/// Qualify a fresh UUID as a user preset.
fn new_id() -> Result<PresetId, PresetError> {
    new_uuid().map(PresetId::user)
}

/// Issue version-four identities for local presets and library entries alike.
pub(super) fn new_uuid() -> Result<uuid::Uuid, PresetError> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes).map_err(invalid)?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    Ok(uuid::Uuid::from_bytes(bytes))
}

/// Capture a new definition independently of the source's reserved ID and translated label.
pub fn snapshot(name: &str, mode: PresetMode, sections: Sections) -> Result<Preset, PresetError> {
    let name = valid_name(name)?;
    Ok(Preset {
        id: new_id()?,
        name: PresetName::Text(name.to_owned()),
        description: PresetName::default(),
        mode,
        sections,
    })
}

/// Export only the codec allowlist. Check the final wire shape before replacing any file.
pub fn export(path: &Path, preset: &Preset) -> Result<(), PresetError> {
    let text = to_export_json(preset);
    parse_preset(&text)?;
    toml_io::write_atomic(path, text.as_bytes(), "preset export").map_err(invalid)
}

/// Export the library snapshot from the same click as the captured workspace.
pub fn export_with_library(
    path: &Path,
    preset: &Preset,
    library: &Library,
) -> Result<Transfer, PresetError> {
    let (portable, facts) = library.for_export(preset)?;
    let text = to_json(&portable);
    parse_preset(&text)?;
    toml_io::write_atomic(path, text.as_bytes(), "preset export").map_err(invalid)?;
    Ok(facts)
}

/// Durable deletion undo also retains any edits made before leaving the deleted selection.
#[derive(Clone, Debug)]
pub struct Removed {
    pub preset: Preset,
    windows: super::sections::windows::session::RemovedWindows,
    draft: Option<KeptDraft>,
    widened: bool,
    /// Once the identity can be remapped, a second click must not manufacture a duplicate.
    restored: std::sync::Arc<std::sync::OnceLock<()>>,
    imported: bool,
    local: Vec<(String, Sections)>,
    shared: Option<Sections>,
    auto: Option<Sections>,
    other_windows: Vec<String>,
}

/// Interactive saves need consent to use a suffix. Import and undo can take it immediately.
#[derive(Debug, PartialEq, Eq)]
pub enum NameCheck {
    Available(String),
    Taken { free: String },
}

impl NameCheck {
    /// Suggest a free name for a new field or a non-interactive operation.
    pub fn suggested(self) -> String {
        match self {
            Self::Available(name) | Self::Taken { free: name } => name,
        }
    }
}

impl PresetState {
    /// Load each valid file independently. Ignore foreign names and links, including duplicate aliases.
    pub fn load_users(&mut self, root: &Path) -> bool {
        let entries = match fs::read_dir(root) {
            Ok(entries) => Some(entries),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                log::warn!("could not read preset catalogue: {error}");
                return false;
            }
        };
        self.user_formats.clear();
        self.users = entries
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                if !e.file_type().ok()?.is_file() || e.path().extension()? != "json" {
                    return None;
                }
                let (preset, number, _) = read_local(&e.path()).ok()?;
                if file(root, &preset.id).ok()? != e.path() {
                    return None;
                }
                if number > super::format_of(&preset.sections) {
                    self.user_formats.insert(preset.id.0.clone(), number);
                }
                Some(preset)
            })
            .collect();
        self.users.sort_by(|a, b| a.id.0.cmp(&b.id.0));
        let missing = |id: &PresetId, mode| {
            id.0.starts_with("user.") && !self.users.iter().any(|p| p.mode == mode && p.id == *id)
        };
        // A directory entry can disappear from this pass because of a read or decode error.
        // Only a missing canonical path proves deletion. A readable replacement is checked by hash.
        let still_present = |id: &PresetId| {
            let Ok(path) = file(root, id) else {
                return false;
            };
            match fs::symlink_metadata(&path) {
                Err(error) => error.kind() != std::io::ErrorKind::NotFound,
                // A readable file with a different identity was skipped by the catalogue.
                Ok(meta) if meta.is_file() => !read_local(&path).is_ok_and(|(p, _, _)| p.id != *id),
                Ok(_) => true,
            }
        };
        let mut repaired = self.drafts.retain(|d| {
            let id = &d.preset().id;
            if !id.0.starts_with("user.") {
                return true;
            }
            match self.users.iter().find(|p| &p.id == id) {
                Some(p) => d.applies_to(Some(p)),
                None => d.previous.is_some() || still_present(id),
            }
        });
        let before = self.drafts.widened.len();
        self.drafts
            .widened
            .retain(|id| self.users.iter().any(|p| &p.id == id) || still_present(id));
        repaired |= before != self.drafts.widened.len();
        for g in self.groups.values_mut() {
            if missing(&g.active_manual, PresetMode::Manual) {
                g.active_manual = mode_default(PresetMode::Manual);
                g.pending_manual_apply = true;
                repaired = true;
            }
        }
        if missing(&self.active_auto, PresetMode::Auto) {
            self.active_auto = mode_default(PresetMode::Auto);
            self.pending_auto_apply = true;
            repaired = true;
        }
        repaired
    }

    /// Prepare a multi-file import on the private journal passed to the serial writer.
    /// Foreign preset and library identities never select records on this machine.
    pub fn prepare_import(
        &mut self,
        mut preset: Preset,
        reserved: &[String],
    ) -> Result<(Preset, Transfer), PresetError> {
        super::format::sanitize_import(&mut preset);
        self.resolve_name(&mut preset, reserved)?;
        preset.id = new_id()?;
        let (library, facts) = self.library.import_links(&mut preset)?;
        let (local, _, _) = super::format::parse_user_file(&to_json(&preset))?;
        self.library = library.into();
        self.imported.insert(local.id.clone());
        self.users.push(local.clone());
        self.invalidate_rows();
        Ok((local, facts))
    }

    /// Disambiguate names in the destination mode, including localized shipped names.
    pub fn add_user(
        &mut self,
        root: &Path,
        mut preset: Preset,
        reserved: &[String],
        imported: bool,
    ) -> Result<PresetId, PresetError> {
        if imported {
            if Library::has_links(&preset) {
                return Err(invalid("library imports require a staged save"));
            }
            super::format::sanitize_import(&mut preset);
        }
        if let std::borrow::Cow::Owned(compact) = super::format::without_implicit(&preset) {
            preset = compact;
        }
        self.resolve_name(&mut preset, reserved)?;
        let path = match file(root, &preset.id) {
            Ok(path) if !self.users.iter().any(|p| p.id == preset.id) && !path.exists() => path,
            _ => {
                preset.id = new_id()?;
                file(root, &preset.id)?
            }
        };
        let preset = self.write_new(&path, &preset)?;
        let id = preset.id.clone();
        if imported {
            self.imported.insert(id.clone());
        }
        self.users.push(preset);
        self.invalidate_rows();
        Ok(id)
    }

    /// Import and undo are non-interactive. Both use the same suggestion as the name field.
    fn resolve_name(&self, preset: &mut Preset, reserved: &[String]) -> Result<(), PresetError> {
        let PresetName::Text(name) = &preset.name else {
            return Err(invalid("expected a plain name"));
        };
        preset.name = PresetName::Text(
            self.check_name(name, preset.mode, reserved, None)?
                .suggested(),
        );
        Ok(())
    }

    /// Renaming can keep the original spelling, but a copy must exclude no existing name.
    pub fn check_name(
        &self,
        name: &str,
        mode: PresetMode,
        reserved: &[String],
        rename: Option<&PresetId>,
    ) -> Result<NameCheck, PresetError> {
        let base = valid_name(name)?;
        let used = |candidate: &str| {
            reserved.iter().any(|s| s == candidate)
                || self.users.iter().any(|p| {
                    p.mode == mode
                        && Some(&p.id) != rename
                        && matches!(&p.name,PresetName::Text(s) if s.trim()==candidate)
                })
        };
        let mut candidate = base.to_owned();
        let mut suffix = 2u64;
        while used(&candidate) {
            let tail = format!(" {suffix}");
            candidate = base.chars().take(64 - tail.len()).collect::<String>() + &tail;
            suffix += 1;
        }
        Ok(if candidate == base {
            NameCheck::Available(candidate)
        } else {
            NameCheck::Taken { free: candidate }
        })
    }

    /// Publish the same numeric representation a later file read will hash.
    fn write_new(&self, path: &Path, preset: &Preset) -> Result<Preset, PresetError> {
        if path.try_exists().map_err(invalid)? || self.users.iter().any(|p| p.id == preset.id) {
            return Err(invalid("preset already exists"));
        }
        let text = to_json(preset);
        let (stored, _, _) = super::format::parse_user_file(&text)?;
        toml_io::write_atomic(path, text.as_bytes(), "user preset").map_err(invalid)?;
        Ok(stored)
    }

    /// Only commit the catalogue change once the file is absent. Never remove a foreign edit.
    pub fn remove_user(&mut self, root: &Path, id: &PresetId) -> Result<Removed, PresetError> {
        let index = self
            .users
            .iter()
            .position(|p| &p.id == id)
            .ok_or_else(|| invalid("not a user preset"))?;
        let path = file(root, id)?;
        if toml_io::is_sealed(&path) {
            return Err(invalid("protected preset definition"));
        }
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(invalid(e)),
            Ok(meta) => {
                if !meta.is_file() || read_local(&path)?.0 != self.users[index] {
                    return Err(invalid("definition changed on disk"));
                }
                if let Err(e) = fs::remove_file(path) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        return Err(invalid(e));
                    }
                }
            }
        }
        let preset = self.users.remove(index);
        self.user_formats.remove(&id.0);
        self.invalidate_rows();
        let mut local = Vec::new();
        let mut other_windows = Vec::new();
        for (group, g) in &mut self.groups {
            if let Some(fields) = g.memory.remove(id) {
                local.push((group.clone(), fields));
            }
            if g.active_manual == *id {
                g.active_manual = mode_default(PresetMode::Manual);
                g.pending_manual_apply = true;
                g.deleted_manual = Some((id.clone(), None));
                other_windows.push(group.clone());
            }
        }
        if self.active_auto == *id {
            self.active_auto = mode_default(PresetMode::Auto);
        }
        if self.undo.as_ref().is_some_and(|entry| entry.preset == *id) {
            self.undo = None;
        }
        Ok(Removed {
            windows: super::sections::windows::session::RemovedWindows::take(self, preset.mode, id),
            draft: self.drafts.take(id, preset.mode),
            widened: self.drafts.widened.remove(id),
            restored: Default::default(),
            preset,
            imported: self.imported.remove(id),
            local,
            other_windows,
            shared: self.profile_memory.remove(id),
            auto: self.auto_memory.remove(id),
        })
    }

    /// Restore the previous selection and return the name actually committed after collisions.
    pub fn restore_user(
        &mut self,
        root: &Path,
        removed: &Removed,
    ) -> Result<PresetName, PresetError> {
        self.restore_user_with_names(root, removed, &[])
            .map(|(_, name)| name)
    }

    /// Undo without displacing a later import, local edits, or a new selection.
    pub fn restore_user_with_names(
        &mut self,
        root: &Path,
        removed: &Removed,
        reserved: &[String],
    ) -> Result<(PresetId, PresetName), PresetError> {
        if removed.restored.get().is_some() {
            return Err(invalid("preset already restored"));
        }
        let mut preset = removed.preset.clone();
        self.resolve_name(&mut preset, reserved)?;
        if self.users.iter().any(|p| p.id == preset.id)
            || file(root, &preset.id)?.try_exists().map_err(invalid)?
        {
            preset.id = new_id()?;
        }
        let preset = self.write_new(&file(root, &preset.id)?, &preset)?;
        let _ = removed.restored.set(());
        let name = preset.name.clone();
        let new_id = preset.id.clone();
        let id = &new_id;
        if let Some(mut item) = removed.draft.clone() {
            item.restore(&preset);
            self.drafts.put(item);
        }
        if removed.widened {
            self.drafts.widened.insert(id.clone());
        }
        self.users.push(preset);
        self.invalidate_rows();
        removed
            .windows
            .restore(self, removed.preset.mode, &removed.preset.id, id);
        if removed.imported {
            self.imported.insert(id.clone());
        }
        for (group, fields) in &removed.local {
            self.group_mut(group)
                .memory
                .insert(id.clone(), fields.clone());
        }
        if let Some(fields) = &removed.shared {
            self.profile_memory.insert(id.clone(), fields.clone());
        }
        if let Some(fields) = &removed.auto {
            self.auto_memory.insert(id.clone(), fields.clone());
        }
        for group in &removed.other_windows {
            let g = self.group_mut(group);
            if g.active_manual != mode_default(PresetMode::Manual)
                || g.deleted_manual
                    .as_ref()
                    .is_none_or(|(previous, _)| previous != &removed.preset.id)
            {
                continue;
            }
            let live = g.deleted_manual.take().and_then(|(_, fields)| fields);
            g.active_manual = id.clone();
            g.pending_manual_apply = !g.pending_manual_apply;
            if let Some(fields) = live {
                self.remember(group, id, fields);
            }
        }
        Ok((new_id, name))
    }
}

#[cfg(test)]
mod tests;
