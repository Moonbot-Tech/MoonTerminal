//! A local caller holding read access to one core, standing in for a host's own binding in tests.

use std::sync::Arc;

use anyhow::{Result, bail, ensure};
use moon_core::station_api::mcp::{AuditEntry, CoreAccess, Scope};

use super::{ActionAccess, ActionIdentity, Denied, LocalAccess};

/// The read-only binding of one peer to one core; it keeps no action journal.
pub(super) struct ReadBinding {
    core: u64,
    identity: ActionIdentity,
}

/// One Unix peer's read access to `core`.
#[cfg(test)]
pub(super) fn read_binding(core: u64, uid: u32) -> Arc<dyn LocalAccess> {
    read_access(core, ActionIdentity::Unix(uid))
}

/// Read access to `core` for whoever `identity` names.
pub(super) fn read_access(core: u64, identity: ActionIdentity) -> Arc<dyn LocalAccess> {
    Arc::new(ReadBinding { core, identity })
}

impl ActionAccess for ReadBinding {
    /// The peer's namespace, apart from any MCP grant.
    fn identity(&self) -> ActionIdentity {
        self.identity.clone()
    }

    /// Read on the one core, and nothing else.
    fn check(&self, scope: Scope, core: u64) -> Result<()> {
        ensure!(
            core == self.core && scope == Scope::Read,
            Denied("core is outside the authorization".into())
        );
        Ok(())
    }

    /// A read-only caller admits no action.
    fn audit(&self, _entry: AuditEntry) -> Result<()> {
        bail!("local action audit is disabled")
    }

    /// No admitted action, so no outcome either.
    fn audit_outcome(&self, _operation: &str, _outcome: &str) -> Result<()> {
        bail!("local action audit is disabled")
    }
}

impl LocalAccess for ReadBinding {
    /// The one grant, after the same per-core check a host makes.
    fn access(&self, scope: Scope, cores: &[u64]) -> Result<Vec<CoreAccess>> {
        for &core in cores {
            self.check(scope, core)?;
        }
        self.check(scope, self.core)?;
        Ok(vec![CoreAccess {
            core: self.core,
            scopes: vec![Scope::Read],
        }])
    }
}
