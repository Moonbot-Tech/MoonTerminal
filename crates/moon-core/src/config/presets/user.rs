//! File-backed user definitions. No external identifier ever becomes a relative path.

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

/// Read at most one byte past the wire limit, even if a selected file grows during the read.
pub fn read(path: &Path) -> Result<Preset, PresetError> {
    let mut text = String::new();
    fs::File::open(path)
        .map_err(invalid)?
        .take(MAX_PRESET_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(invalid)?;
    let preset = parse_preset(&text)?;
    if !matches!(&preset.name, PresetName::Text(name) if !name.trim().is_empty() && !name.contains(char::is_control))
    {
        return Err(invalid("invalid preset name"));
    }
    Ok(preset)
}

/// Local files are addressed only by canonical, application-generated IDs.
fn file(root: &Path, id: &PresetId) -> Result<PathBuf, PresetError> {
    let uuid =
        id.0.strip_prefix("user.")
            .and_then(|s| uuid::Uuid::parse_str(s).ok())
            .filter(|u| PresetId::user(u) == *id)
            .ok_or_else(|| invalid("invalid local identity"))?;
    Ok(paths::user_preset_file(root, uuid))
}

/// Generate a random version-four UUID without requiring another feature or dependency.
fn new_id() -> Result<PresetId, PresetError> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes).map_err(invalid)?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    Ok(PresetId::user(uuid::Uuid::from_bytes(bytes)))
}

/// Capture a new definition independently of the source's reserved ID and translated label.
pub fn snapshot(name: &str, mode: PresetMode, sections: Sections) -> Result<Preset, PresetError> {
    let name = name.trim();
    if name.is_empty() || name.contains(char::is_control) || name.chars().count() > 64 {
        return Err(invalid("invalid preset name"));
    }
    Ok(Preset {
        id: new_id()?,
        name: PresetName::Text(name.to_owned()),
        description: PresetName::default(),
        mode,
        builtin_version: 0,
        sections,
    })
}

/// Export only the codec allowlist. Check the final wire shape before replacing any file.
pub fn export(path: &Path, preset: &Preset) -> Result<(), PresetError> {
    let text = to_export_json(preset);
    parse_preset(&text)?;
    toml_io::write_atomic(path, text.as_bytes(), "preset export").map_err(invalid)
}

/// Durable deletion undo also retains any edits made before leaving the deleted selection.
#[derive(Clone, Debug)]
pub struct Removed {
    pub preset: Preset,
    imported: bool,
    local: Vec<(String, Sections)>,
    shared: Option<Sections>,
    auto: Option<Sections>,
    other_windows: Vec<String>,
}

impl PresetState {
    /// Load each valid file independently. Ignore foreign names and links, including duplicate aliases.
    pub fn load_users(&mut self, root: &Path) {
        let Ok(entries) = fs::read_dir(root) else {
            return;
        };
        self.users = entries
            .flatten()
            .filter_map(|e| {
                if !e.file_type().ok()?.is_file() || e.path().extension()? != "json" {
                    return None;
                }
                let preset = read(&e.path()).ok()?;
                (file(root, &preset.id).ok()? == e.path()).then_some(preset)
            })
            .collect();
        self.users.sort_by(|a, b| a.id.0.cmp(&b.id.0));
    }

    /// Disambiguate names in the destination mode, including localized shipped names.
    pub fn add_user(
        &mut self,
        root: &Path,
        mut preset: Preset,
        reserved: &[String],
        imported: bool,
    ) -> Result<PresetId, PresetError> {
        let PresetName::Text(name) = &preset.name else {
            return Err(invalid("expected a plain name"));
        };
        let base = name.trim();
        if base.is_empty() || base.contains(char::is_control) || base.chars().count() > 64 {
            return Err(invalid("invalid preset name"));
        }
        let used = |candidate: &str| {
            reserved.iter().any(|s| s == candidate)
                || self.users.iter().any(|p| {
                    p.mode == preset.mode && matches!(&p.name,PresetName::Text(s) if s==candidate)
                })
        };
        let mut candidate = base.to_owned();
        let mut suffix = 2u64;
        while used(&candidate) {
            let tail = format!(" {suffix}");
            candidate = base.chars().take(64 - tail.len()).collect::<String>() + &tail;
            suffix += 1;
        }
        preset.name = PresetName::Text(candidate);
        if file(root, &preset.id).is_err()
            || self.users.iter().any(|p| p.id == preset.id)
            || file(root, &preset.id)?.exists()
        {
            preset.id = new_id()?;
        }
        self.write_new(root, &preset)?;
        let id = preset.id.clone();
        if imported {
            self.imported.insert(id.clone());
        }
        self.users.push(preset);
        Ok(id)
    }

    /// Validate before touching disk. Never overwrite an existing definition on undo.
    fn write_new(&self, root: &Path, preset: &Preset) -> Result<(), PresetError> {
        let path = file(root, &preset.id)?;
        if path.try_exists().map_err(invalid)? || self.users.iter().any(|p| p.id == preset.id) {
            return Err(invalid("preset already exists"));
        }
        let text = to_json(preset);
        parse_preset(&text)?;
        toml_io::write_atomic(&path, text.as_bytes(), "user preset").map_err(invalid)
    }

    /// The caller switches the current workspace first so the undo captures its latest edits.
    pub fn remove_user(&mut self, root: &Path, id: &PresetId) -> Result<Removed, PresetError> {
        let index = self
            .users
            .iter()
            .position(|p| &p.id == id)
            .ok_or_else(|| invalid("not a user preset"))?;
        let path = file(root, id)?;
        if read(&path)? != self.users[index] {
            return Err(invalid("definition changed on disk"));
        }
        fs::remove_file(path).map_err(invalid)?;
        let preset = self.users.remove(index);
        let mut local = Vec::new();
        let mut other_windows = Vec::new();
        for (group, g) in &mut self.groups {
            if let Some(fields) = g.memory.remove(id) {
                local.push((group.clone(), fields));
            }
            if g.active_manual == *id {
                g.active_manual = mode_default(PresetMode::Manual);
                g.pending_manual_apply = true;
                other_windows.push(group.clone());
            }
        }
        if self.active_auto == *id {
            self.active_auto = mode_default(PresetMode::Auto);
        }
        self.undo = None;
        Ok(Removed {
            preset,
            imported: self.imported.remove(id),
            local,
            other_windows,
            shared: self.profile_memory.remove(id),
            auto: self.auto_memory.remove(id),
        })
    }

    /// Only restore other windows that still await the fallback, never overwrite a later choice.
    pub fn restore_user(&mut self, root: &Path, removed: &Removed) -> Result<(), PresetError> {
        self.write_new(root, &removed.preset)?;
        let id = &removed.preset.id;
        self.users.push(removed.preset.clone());
        if removed.imported {
            self.imported.insert(id.clone());
        }
        for (group, fields) in &removed.local {
            self.group_mut(group)
                .memory
                .insert(id.clone(), fields.clone());
        }
        for group in &removed.other_windows {
            let g = self.group_mut(group);
            if g.pending_manual_apply {
                g.active_manual = id.clone();
                g.pending_manual_apply = false;
            }
        }
        if let Some(fields) = &removed.shared {
            self.profile_memory.insert(id.clone(), fields.clone());
        }
        if let Some(fields) = &removed.auto {
            self.auto_memory.insert(id.clone(), fields.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
