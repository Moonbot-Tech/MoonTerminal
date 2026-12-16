//! When automation's connection proof is minted, kept and withdrawn.
//!
//! Automation binds a preview to the exact connection, process and market it ran on
//! (`crate::automation::ConnectionOrigin`), and vouches for a strategy's "active" / "stopped" only
//! with a runtime packet seen on that same connection. This module decides when the feed holds
//! such a proof. Nothing is minted while AI access is off (`feed::ai_access`): the feed then only
//! remembers which packets this connection brought, so a terminal whose user switches the access
//! on can qualify them without reconnecting the core.
//!
//! Proofs are withdrawn on link loss, server restart, market switch or a change to the pinned
//! identity. Domain and lifecycle queues are separate, so packets drained in a boundary pass
//! cannot qualify the next connection. The next proof is minted after a boundary-free lifecycle
//! drain, once Ready and with confirmed identity where the core supplies it.
//!
//! The two hosts recover from a lost link differently. The station replaces its SDK client to
//! obtain fresh schema, saved and runtime packets. The terminal keeps its client, since charts,
//! orders and the market provider live on it ([`ProofLifecycle::for_kept_client`]), and asks the
//! core for nothing: the runtime proof comes back with the next run-state packet, the saved one
//! only when the core volunteers its full list again, and until then strategy edits stay refused.
//! The schema describes the process, not the link, so it stays proven while that process answers.
//! After a restart it is unproven until the SDK happens to request the new one, which it does when
//! the core asks for its strategies outside initialization; nothing here can ask for it sooner.
//!
//! Generic over the proof type so the decisions are testable without a live client.

use moonproto::state::StratEvent;

/// Older Linux cores may crash on an unknown Engine request. The SDK requires 7.72 L7.
pub(super) fn supports_saved_snapshot_request(version: u32, suffix: Option<&str>) -> bool {
    match version {
        773.. => true,
        772 => suffix
            .and_then(|suffix| suffix.strip_prefix('L'))
            .and_then(|build| build.parse::<u32>().ok())
            .is_some_and(|build| build >= 7),
        _ => false,
    }
}

/// A deliberate full pull replaces SDK state and can clear pending edits. Qualify new saved
/// evidence only after the SDK finishes that pull, including when a full push raced its reply.
pub(super) enum SavedSnapshotPull<T> {
    Idle,
    Waiting { ticket: T, observed_full: bool },
    Finished,
}

impl<T> SavedSnapshotPull<T> {
    pub(super) fn attempted(&mut self, ticket: Option<T>) {
        *self = ticket.map_or(Self::Finished, |ticket| Self::Waiting {
            ticket,
            observed_full: false,
        });
    }

    pub(super) fn full_observed(&mut self, full: bool, completed: impl FnOnce(&T) -> bool) -> bool {
        let Self::Waiting {
            ticket,
            observed_full,
        } = self
        else {
            return full;
        };
        *observed_full |= full;
        if !completed(ticket) {
            return false;
        }
        let observed = *observed_full;
        *self = Self::Finished;
        observed
    }
}

/// The strategy packets of one domain drain that a proof can rest on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct StrategyPackets {
    /// The core reported its run state.
    pub(super) runtime: bool,
    /// The SDK applied a full saved-strategy snapshot.
    pub(super) full_snapshot: bool,
    /// The drain's last schema event: decoded, or failed to parse.
    pub(super) schema: Option<bool>,
}

impl StrategyPackets {
    /// Note one strategy event, in drain order.
    pub(super) fn note(&mut self, event: &StratEvent) {
        match event {
            StratEvent::RuntimeState { .. } => self.runtime = true,
            StratEvent::SnapshotFull { .. } => self.full_snapshot = true,
            StratEvent::SchemaApplied { .. } => self.schema = Some(true),
            StratEvent::SchemaParseFailed { .. } => self.schema = Some(false),
            _ => {}
        }
    }
}

/// Which proofs changed, for the caller to publish: the connection proof to the client slot
/// (`SharedMoonClient::set_automation_origin`), the runtime proof as
/// `FeedMsg::StrategyRuntimeObserved`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Changed {
    /// The connection proof was minted or withdrawn.
    pub(super) origin: bool,
    /// The runtime proof was set or withdrawn.
    pub(super) runtime: bool,
}

/// The feed's automation proofs for one client run.
#[derive(Debug)]
pub(super) struct ProofLifecycle<O> {
    /// The connection proof minted from the current, confirmed identity.
    origin: Option<O>,
    /// The connection proof under which a native strategy runtime packet was accepted.
    runtime: Option<O>,
    /// A runtime packet arrived after the last boundary while no connection proof was held (before
    /// the first Ready, or while a refreshed identity waited for its mint); the next mint vouches
    /// for it.
    runtime_unbound: bool,
    /// Proof for the accepted full saved-strategy snapshot on this connection.
    saved: Option<O>,
    /// A full snapshot was observed during init before the connection proof could be minted.
    saved_unbound: bool,
    /// A successfully decoded strategy schema bound to the current process and client.
    schema: Option<O>,
    schema_unbound: bool,
    /// This host keeps the SDK client across a lost link; see the module documentation.
    keeps_client: bool,
    /// A schema was decoded from the process now answering. Read by a kept client alone.
    schema_of_process: bool,
    /// A different process took over this client at least once, so a schema drained together with
    /// a boundary may be the departed one's.
    process_changed: bool,
    /// The runtime proof was withdrawn only because the identity refreshed, not by a boundary:
    /// the process that sent the packet is still the one answering, so the next mint restores it.
    runtime_carry: bool,
    /// The core switched market. Nothing is minted again on this client; the respawn the switch
    /// requests replaces the whole run.
    retired: bool,
}

impl<O> Default for ProofLifecycle<O> {
    fn default() -> Self {
        Self {
            origin: None,
            runtime: None,
            runtime_unbound: false,
            saved: None,
            saved_unbound: false,
            schema: None,
            schema_unbound: false,
            keeps_client: false,
            schema_of_process: false,
            process_changed: false,
            runtime_carry: false,
            retired: false,
        }
    }
}

impl<O: Clone> ProofLifecycle<O> {
    /// The lifecycle of a host that keeps its SDK client across a lost link: the terminal.
    pub(super) fn for_kept_client() -> Self {
        Self {
            keeps_client: true,
            ..Self::default()
        }
    }

    /// The connection proof currently held.
    pub(super) fn origin(&self) -> Option<&O> {
        self.origin.as_ref()
    }

    /// The runtime proof currently held.
    pub(super) fn runtime(&self) -> Option<&O> {
        self.runtime.as_ref()
    }

    pub(super) fn saved(&self) -> Option<&O> {
        self.saved.as_ref()
    }

    pub(super) fn schema(&self) -> Option<&O> {
        self.schema.as_ref()
    }

    /// A lifecycle boundary: the link dropped or resumed, a different process answers, or the
    /// market changed. Retained schema, saved values and runtime packets cannot prove the next one.
    pub(super) fn boundary(&mut self) -> Changed {
        self.runtime_unbound = false;
        self.saved_unbound = false;
        self.schema_unbound = false;
        self.runtime_carry = false;
        self.withdraw()
    }

    /// The core switched market: a boundary after which this run never mints again.
    pub(super) fn retire(&mut self) -> Changed {
        self.retired = true;
        self.server_restarted()
    }

    /// A different MoonBot process answers (`LifecycleEvent::ServerRestart`): a boundary after
    /// which nothing the predecessor reported, retained by the library, may vouch again.
    pub(super) fn server_restarted(&mut self) -> Changed {
        self.process_changed = true;
        self.schema_of_process = false;
        self.boundary()
    }

    /// One feed pass under the process's AI access switch: [`Self::refresh`] while it is on, the
    /// withdrawal of a held proof once it is off, and nothing at all while it stays off.
    pub(super) fn pass(
        &mut self,
        access: bool,
        eligible: bool,
        stale: impl FnOnce(&O) -> bool,
        capture: impl FnOnce() -> Option<O>,
    ) -> Changed {
        if access {
            self.refresh(eligible, stale, capture)
        } else if self.origin.is_some() {
            self.suspend()
        } else {
            Changed::default()
        }
    }

    /// AI access was switched off: every proof goes, while the packets this connection brought
    /// stay remembered for the next mint. Only a terminal has the switch, so its kept schema needs
    /// no note here.
    fn suspend(&mut self) -> Changed {
        self.runtime_unbound |= self.runtime.is_some();
        self.saved_unbound |= self.saved.is_some();
        self.withdraw()
    }

    /// The Ready that ends an interrupted initialization on a kept client. The SDK buffered its
    /// packets across the interruption, so those seen so far prove nothing; the schema does unless
    /// another process took over meanwhile.
    pub(super) fn interrupted_init(&mut self) -> Changed {
        self.schema_of_process &= !self.process_changed;
        self.boundary()
    }

    /// The status left Ready. Active proofs go; packets already seen during init are kept
    /// for the first mint, since init steps are not Ready and are not boundaries either.
    pub(super) fn not_ready(&mut self) -> Changed {
        self.runtime_carry = false;
        self.withdraw()
    }

    /// `Event::IdentityUpdated` was drained, confirming or invalidating the identity. The proof
    /// no longer matches a refreshed identity, so it goes; a runtime proof is carried to the next
    /// mint unless a boundary intervenes.
    pub(super) fn identity_updated(&mut self) -> Changed {
        self.runtime_carry |= self.runtime.is_some();
        self.withdraw()
    }

    /// The post-lifecycle check of one feed pass: drop a proof that stopped matching, or mint
    /// one when none is held.
    ///
    /// A dropped proof is not re-minted in the same call, so a change the feed has not drained
    /// yet (a restart's lifecycle event) gets one more pass to arrive first.
    ///
    /// Args:
    ///     eligible: The core is Ready, this pass crossed no boundary and no restart's identity is withheld.
    ///     stale: Whether a held proof no longer matches the live client.
    ///     capture: Mint a proof from the current snapshot; `None` when the core has no exchange
    ///         code or no confirmed identity.
    pub(super) fn refresh(
        &mut self,
        eligible: bool,
        stale: impl FnOnce(&O) -> bool,
        capture: impl FnOnce() -> Option<O>,
    ) -> Changed {
        if let Some(origin) = &self.origin {
            if stale(origin) {
                return self.identity_updated();
            }
            return Changed::default();
        }
        if self.retired || !eligible {
            return Changed::default();
        }
        let Some(origin) = capture() else {
            return Changed::default();
        };
        let runtime =
            std::mem::take(&mut self.runtime_unbound) | std::mem::take(&mut self.runtime_carry);
        if runtime {
            self.runtime = Some(origin.clone());
        }
        if std::mem::take(&mut self.saved_unbound) {
            self.saved = Some(origin.clone());
        }
        if std::mem::take(&mut self.schema_unbound) | self.schema_of_process {
            self.schema = Some(origin.clone());
        }
        self.origin = Some(origin);
        Changed {
            origin: true,
            runtime,
        }
    }

    /// A native strategy runtime packet was drained.
    ///
    /// Args:
    ///     boundary_pass: This feed pass also drained a lifecycle boundary. Lifecycle and domain
    ///         events travel on separate queues, so a packet drained in such a pass may predate
    ///         the boundary and is not evidence about the connection after it.
    ///     current: Whether the held proof still matches the live client.
    pub(super) fn runtime_packet(
        &mut self,
        boundary_pass: bool,
        current: impl FnOnce(&O) -> bool,
    ) -> Changed {
        if boundary_pass || self.retired {
            return Changed::default();
        }
        match &self.origin {
            Some(origin) if current(origin) => {
                self.runtime = Some(origin.clone());
                Changed {
                    origin: false,
                    runtime: true,
                }
            }
            Some(_) => Changed::default(),
            None => {
                self.runtime_unbound = true;
                Changed::default()
            }
        }
    }

    /// Bind one SDK full snapshot. Reconnect alone cannot requalify retained strategy rows.
    pub(super) fn full_saved_snapshot(
        &mut self,
        boundary_pass: bool,
        current: impl FnOnce(&O) -> bool,
    ) -> bool {
        if boundary_pass || self.retired || self.saved.is_some() {
            return false;
        }
        match &self.origin {
            Some(origin) if current(origin) => {
                self.saved = Some(origin.clone());
                true
            }
            Some(_) => false,
            None => {
                self.saved_unbound = true;
                false
            }
        }
    }

    /// A decoded schema can qualify admission; a parse failure withdraws that coverage.
    pub(super) fn schema_packet(
        &mut self,
        applied: bool,
        boundary_pass: bool,
        current: impl FnOnce(&O) -> bool,
    ) -> bool {
        // A kept client's schema belongs to the process, not to the link: a boundary pass
        // disqualifies it only once another process has taken over.
        let foreign = boundary_pass && (!self.keeps_client || self.process_changed);
        if foreign || self.retired {
            return false;
        }
        self.schema_of_process = self.keeps_client && applied;
        if !applied {
            self.schema_unbound = false;
            return self.schema.take().is_some();
        }
        match &self.origin {
            Some(origin) if current(origin) => {
                self.schema = Some(origin.clone());
                true
            }
            Some(_) => false,
            None => {
                self.schema_unbound = true;
                false
            }
        }
    }

    /// Withdraw the connection, saved snapshot and runtime proofs.
    fn withdraw(&mut self) -> Changed {
        self.saved = None;
        self.schema = None;
        Changed {
            origin: self.origin.take().is_some(),
            runtime: self.runtime.take().is_some(),
        }
    }
}

#[cfg(test)]
mod tests;
