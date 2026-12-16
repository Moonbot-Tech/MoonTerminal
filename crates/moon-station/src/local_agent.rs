//! The Station's side of the local channel (`moon_ai::mcp::local`): the one Unix user it is open to,
//! that user's scopes per core, and the private journal of its actions.

use std::collections::VecDeque;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use moon_ai::mcp::local::{LocalServer, Peer};
use moon_ai::mcp::{ActionAccess, ActionIdentity, Denied, LocalAccess, LocalClient};
use moon_core::config::paths;
use moon_core::station_api::mcp::{AuditEntry, CoreAccess, Scope, TracedOrder};
use serde::Deserialize;

/// Owner-supplied identity and per-core scopes. The local agent starts only with this section.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(from = "ConfigFile")]
pub(crate) struct Config {
    peer_uid: u32,
    access: Vec<CoreGrant>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct CoreGrant {
    core: u64,
    scopes: Vec<Scope>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum ConfigFile {
    PerCore {
        peer_uid: u32,
        access: Vec<CoreGrant>,
    },
    Legacy {
        peer_uid: u32,
        core: u64,
        scopes: Vec<Scope>,
    },
}

impl From<ConfigFile> for Config {
    fn from(file: ConfigFile) -> Self {
        match file {
            ConfigFile::PerCore { peer_uid, access } => Self { peer_uid, access },
            ConfigFile::Legacy {
                peer_uid,
                core,
                scopes,
            } => Self {
                peer_uid,
                access: vec![CoreGrant { core, scopes }],
            },
        }
    }
}

impl Config {
    /// Require at least one explicit core grant with read access.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.peer_uid != 0,
            "local agent requires a non-root peer UID"
        );
        ensure!(
            !self.access.is_empty(),
            "local agent requires at least one core"
        );
        let mut seen = std::collections::BTreeSet::new();
        for entry in &self.access {
            ensure!(entry.core != 0, "local agent requires a stable core UID");
            ensure!(
                seen.insert(entry.core),
                "local agent core UID {} is listed twice",
                entry.core
            );
            ensure!(
                entry.scopes.contains(&Scope::Read),
                "local agent core UID {} requires read scope",
                entry.core
            );
        }
        Ok(())
    }

    /// The configured core UIDs must exist in the enclosing Station file.
    pub fn cores(&self) -> impl Iterator<Item = u64> + '_ {
        self.access.iter().map(|entry| entry.core)
    }

    fn scopes_on(&self, core: u64) -> Option<&[Scope]> {
        self.access
            .iter()
            .find(|entry| entry.core == core)
            .map(|entry| entry.scopes.as_slice())
    }

    /// Whether the binding can prepare any action through the shared owner.
    fn can_act(&self) -> bool {
        self.access
            .iter()
            .any(|entry| entry.scopes.iter().any(|scope| *scope != Scope::Read))
    }
}

/// The binding comes from the owner's config, and belongs only to the verified Unix peer.
pub(crate) struct Binding {
    config: Config,
    active: AtomicBool,
    audit: Option<Mutex<Journal>>,
}

impl ActionAccess for Binding {
    /// Keep Unix operation ownership separate from MCP grants.
    fn identity(&self) -> ActionIdentity {
        ActionIdentity::Unix(self.config.peer_uid)
    }

    /// Reject a disabled binding, another core or an action outside the configured scopes.
    fn check(&self, scope: Scope, core: u64) -> Result<()> {
        self.ensure_active()?;
        let scopes = self
            .config
            .scopes_on(core)
            .with_context(|| Denied("core is outside the authorization".into()))?;
        ensure!(
            scopes.contains(&scope),
            Denied("action requires a scope absent from this core's binding".into())
        );
        Ok(())
    }

    /// Persist admission under the verified Unix identity before the feed sees the action.
    fn audit(&self, mut entry: AuditEntry) -> Result<()> {
        entry.grant_id = format!("unix:{}", self.config.peer_uid);
        self.journal()?.change(|entries| {
            entries.push_back(entry);
            while entries.len() > 256 {
                entries.pop_front();
            }
            true
        })
    }

    /// Look up a historical receipt only for the same Unix identity and currently readable cores.
    fn operation_receipt(&self, id: &str) -> Result<Option<AuditEntry>> {
        self.ensure_active()?;
        if self.audit.is_none() {
            return Ok(None);
        }
        let identity = format!("unix:{}", self.config.peer_uid);
        Ok(self
            .journal()?
            .entries
            .iter()
            .rev()
            .find(|entry| {
                !id.is_empty()
                    && entry.operation == id
                    && entry.grant_id == identity
                    && !entry.cores.is_empty()
                    && entry
                        .cores
                        .iter()
                        .all(|core| self.check(Scope::Read, *core).is_ok())
            })
            .cloned())
    }

    /// Update the admitted record with the shared owner’s latest outcome.
    fn audit_outcome(&self, operation: &str, outcome: &str) -> Result<()> {
        let identity = format!("unix:{}", self.config.peer_uid);
        self.journal()?.change(|entries| {
            let Some(entry) = entries
                .iter_mut()
                .rev()
                .find(|e| e.operation == operation && e.grant_id == identity)
            else {
                return false;
            };
            entry.outcome = outcome.into();
            true
        })
    }

    /// Store the matched order on the admitted record, so a later restart can still find it.
    fn audit_order(&self, operation: &str, order: &TracedOrder) -> Result<()> {
        let identity = format!("unix:{}", self.config.peer_uid);
        self.journal()?.change(|entries| {
            let Some(entry) = entries
                .iter_mut()
                .rev()
                .find(|e| e.operation == operation && e.grant_id == identity)
            else {
                return false;
            };
            entry.order = Some(order.clone());
            true
        })
    }
}

impl LocalAccess for Binding {
    /// Every configured core with its scopes, once `scope` is held on each of `cores`.
    fn access(&self, scope: Scope, cores: &[u64]) -> Result<Vec<CoreAccess>> {
        self.ensure_active()?;
        for &core in cores {
            self.check(scope, core)?;
        }
        ensure!(
            !cores.is_empty()
                || self
                    .config
                    .access
                    .iter()
                    .any(|entry| entry.scopes.contains(&scope)),
            Denied("action requires a scope absent from this binding".into())
        );
        Ok(self
            .config
            .access
            .iter()
            .map(|entry| CoreAccess {
                core: entry.core,
                scopes: entry.scopes.clone(),
            })
            .collect())
    }
}

impl Binding {
    fn ensure_active(&self) -> Result<()> {
        ensure!(
            self.active.load(Ordering::Acquire),
            Denied("local agent access disabled".into())
        );
        Ok(())
    }

    /// Keep the admission and outcome writes serialized in the private agent journal.
    fn journal(&self) -> Result<std::sync::MutexGuard<'_, Journal>> {
        self.audit
            .as_ref()
            .context("local action audit is disabled")?
            .lock()
            .map_err(|_| anyhow::anyhow!("local action audit unavailable"))
    }
}

/// Bounded action evidence; operation admission and receipts still belong to the shared owner.
struct Journal {
    path: PathBuf,
    entries: VecDeque<AuditEntry>,
}

impl Journal {
    /// Recover existing receipts with read scope. Only an action-capable binding writes recovery.
    fn open(path: PathBuf, writable: bool) -> Result<Option<Self>> {
        let dir = path.parent().context("local agent audit directory")?;
        if writable {
            match std::fs::DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        let metadata = match std::fs::symlink_metadata(dir) {
            Ok(metadata) => metadata,
            Err(e) if !writable && e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            metadata.is_dir() && metadata.permissions().mode() & 0o077 == 0,
            "local agent audit directory must be private"
        );
        let entries = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("read local action audit")?,
            Err(e) if !writable && e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => VecDeque::new(),
            Err(e) => return Err(e.into()),
        };
        let mut journal = Self { path, entries };
        let recover = |entries: &mut VecDeque<AuditEntry>| {
            let mut changed = false;
            for entry in entries {
                if matches!(
                    entry.outcome.as_str(),
                    "admitted" | "queued_in_runtime" | "submitted"
                ) {
                    entry.outcome = "unknown".into();
                    changed = true;
                }
            }
            changed
        };
        if writable {
            journal.change(recover)?;
        } else {
            recover(&mut journal.entries);
        }
        Ok(Some(journal))
    }

    /// Publish a journal update only after the existing atomic file writer succeeds.
    fn change(&mut self, update: impl FnOnce(&mut VecDeque<AuditEntry>) -> bool) -> Result<()> {
        let mut next = self.entries.clone();
        if update(&mut next) {
            moon_core::config::write_file_atomic(
                &self.path,
                &serde_json::to_vec(&next)?,
                "local agent audit",
            )?;
            self.entries = next;
        }
        Ok(())
    }
}

/// The independent local socket over the existing Station owner and report replica.
pub(crate) struct LocalAgent {
    binding: Arc<Binding>,
    _server: LocalServer,
}

impl LocalAgent {
    /// Bind the protected local endpoint and wake the Station owner only for work it owns.
    pub fn start(config: Config, runtime: &Path, client: LocalClient) -> Result<Self> {
        let can_act = config.can_act();
        let audit = match Journal::open(paths::station_local_agent_audit(), can_act) {
            Ok(journal) => journal.map(Mutex::new),
            Err(error) if !can_act => {
                log::warn!("local agent retained receipts unavailable: {error:#}");
                None
            }
            Err(error) => return Err(error),
        };
        let peer = Peer::Unix(config.peer_uid);
        let binding = Arc::new(Binding {
            config,
            active: AtomicBool::new(true),
            audit,
        });
        let server = LocalServer::start(
            &runtime.join(paths::STATION_LOCAL_AGENT_SOCKET_FILE),
            peer,
            binding.clone(),
            client,
        )?;
        Ok(Self {
            binding,
            _server: server,
        })
    }

    /// The binding is immutable. A changed operator config revokes the running binding until restart.
    pub fn check_reload(&self, config: Option<&Config>) {
        if config != Some(&self.binding.config) {
            self.binding.active.store(false, Ordering::Release);
        }
    }
}

impl Drop for LocalAgent {
    /// Revoke queued admission checks before the server closes the endpoint.
    fn drop(&mut self) {
        self.binding.active.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests;
