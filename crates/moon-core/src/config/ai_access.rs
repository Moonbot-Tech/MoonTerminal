//! AI access to this terminal's cores: the user's switch, and what an AI client may do on each core.
//!
//! Saved as `[ai_access]` of `settings.toml`. A file without it reads as switched off, and so does a
//! section this build cannot read: the field goes through `tolerant`, which must never widen access.

use serde::{Deserialize, Serialize};

use super::servers::ServerConfig;
use crate::station_api::mcp::{CoreAccess, Scope};

/// The saved choice. What a host grants of it is the host's to narrow further.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AiAccessConfig {
    /// Whether AI clients on this computer may reach the terminal at all.
    #[serde(default)]
    pub enabled: bool,
    /// The cores whose rights the user set apart from the default, which is reading. One without
    /// `read` is excluded whatever else it lists.
    #[serde(default)]
    pub cores: Vec<CoreAccess>,
}

impl AiAccessConfig {
    /// Whether an AI client may use `scope` on `core`. A core the list does not name may be read. A
    /// core a hand-edited file names twice holds only what both entries give.
    pub fn allows(&self, core: u64, scope: Scope) -> bool {
        let mut listed = self.cores.iter().filter(|e| e.core == core).peekable();
        if listed.peek().is_none() {
            return scope == Scope::Read;
        }
        listed.all(|e| e.scopes.contains(&Scope::Read) && e.scopes.contains(&scope))
    }

    /// Replace the rights of `core`; an empty list excludes it.
    pub fn set_scopes(&mut self, core: u64, scopes: Vec<Scope>) {
        self.cores.retain(|e| e.core != core);
        // The default is stored by absence.
        if scopes != [Scope::Read] {
            self.cores.push(CoreAccess { core, scopes });
        }
    }

    /// Drop the rights of cores that left the configuration, so none outlive the core they were
    /// given on. An exclusion, however it is written, stays: it grants nothing, and a core that
    /// returns under its own uid (a restored `servers.enc`) must not come back readable.
    pub(super) fn forget_rights_of_gone(&mut self, servers: &[ServerConfig]) {
        let gone: Vec<u64> = self
            .cores
            .iter()
            .map(|e| e.core)
            .filter(|&core| self.allows(core, Scope::Read))
            .filter(|&core| servers.iter().all(|s| s.uid != core))
            .collect();
        self.cores.retain(|e| !gone.contains(&e.core));
    }
}

#[cfg(test)]
mod tests;
