//! Update phases, outcomes, history rows, and timeout budgets.

use super::*;

/// How long a `Sent` command may sit without the core ever leaving `Ready`, before this gives up
/// and assumes nothing happened (`Failed(NeverDropped)`, which stalls the lane).
///
/// An addressed update (MoonBot 7.73 N6+) whose core has reported a stage or a ready package is
/// working, not silent, and gets [`DROP_TO_READY_TIMEOUT_MS`] from the same send instead.
///
/// MEASURED 2026-08-31 on the author's own fleet: two cores completed a full MoonBot
/// update-and-restart in 24 s and 28 s, send to settled. Both bounds stay where they are: they
/// are outage budgets, not expectations, and 180 s / 900 s against a ~26 s reality is deliberate
/// headroom for a slow link or a large download. The figure is recorded so nobody re-opens this
/// as an unknown; it is not a reason to tighten either number.
pub(super) const SEND_TO_DROP_TIMEOUT_MS: i64 = 180_000;

/// How long a `Waiting` core may stay away before this gives up (`Failed(Timeout)`, which stalls
/// the lane). Measure from `sent_at` so a slow shutdown cannot extend the wait.
///
/// Same measurement as [`SEND_TO_DROP_TIMEOUT_MS`].
pub(super) const DROP_TO_READY_TIMEOUT_MS: i64 = 900_000;

/// Retained history ring size -- about ten full campaigns on a 200-core fleet.
pub(super) const HISTORY_CAP: usize = 2_000;

/// The same event in wall time for display and monotonic time for elapsed waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateTime {
    pub unix_ms: i64,
    pub instant: Instant,
}

impl UpdateTime {
    pub(super) fn elapsed_since(self, since: Instant) -> i64 {
        self.instant.saturating_duration_since(since).as_millis() as i64
    }
}

/// Phase of one core's update attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreUpdatePhase {
    /// Waiting for its lane to free up. `held` mirrors the lane's `stalled` flag, so a row can
    /// draw itself without a second lookup.
    Queued {
        lane: IpAddr,
        held: bool,
        /// The instant this core was FIRST popped and found not Ready, or `None` if it has
        /// never failed that check. Distinct from `AttemptMeta::started_ms` (when this attempt
        /// was ENQUEUED): a fleet routinely holds a core queued far longer than
        /// [`SEND_TO_DROP_TIMEOUT_MS`] behind a busy or stalled lane, and measuring the bound
        /// from enqueue would defeat the not-Ready grace window for exactly the deep-queue case
        /// it exists for. Cleared back to `None` the moment the core is seen Ready at a pop, so
        /// two blips hours apart never accumulate toward one bound.
        not_ready_since: Option<Instant>,
    },
    /// The update command was sent; the core has not yet been observed leaving `Ready`. An
    /// addressed update also returns here from `Waiting` when the link came back to the same
    /// process, which still reports the request in progress.
    Sent {
        target: UpdateTarget,
        /// Baseline build reported before this attempt, or `None` if the core had never reported
        /// one -- captured fresh at the moment this command was sent, never at enqueue: a core can
        /// sit queued for a while, and the send is the instant this value actually describes.
        from: Option<u32>,
        /// Letter paired with `from`, captured at the same instant. `None` when the core had
        /// reported no letter. Not folded from `Some("")`.
        from_suffix: Option<String>,
        /// `CoreData::conn_epoch` read at the same moment as `from`, above. The completion
        /// predicate proves the core actually departed by comparing against THIS baseline, not
        /// against whatever epoch happened to be current when the core was merely enqueued -- a
        /// core can leave and return for reasons that have nothing to do with this update while
        /// queued, and a baseline taken then would misread that unrelated departure as the
        /// update's.
        epoch0: u64,
        sent_at: UpdateTime,
        /// `CoreData::update_rejects` read at the same instant as `from` and `epoch0`, above. A
        /// rejection is attributed to THIS attempt only if the counter has moved past this
        /// baseline -- the same snapshot/compare idiom `epoch0` already uses, and for the same
        /// reason: a core can be rejected for a PRIOR attempt's target while this one sits queued
        /// behind it, and a baseline taken at send time is what keeps that from being misread as
        /// this attempt's own refusal.
        ///
        /// RESIDUAL, deliberately unfixed: this counter proves the rejection was OBSERVED after
        /// the send, never that it was CAUSED by it -- `ServerLogEvent` carries only a time and
        /// free text, no command id and no target identifier (MoonProto `events/types.rs:143-145`),
        /// so there is no wire correlator to check instead. A `BGF-SUB4` line already in flight at
        /// send time can be counted after this snapshot and misattributed to this attempt. Bounded
        /// three ways, matching the false-positive analysis in
        /// [`crate::feed::is_core_update_rejection`]: the
        /// departure check runs first in the arm that reads this field, so a core that actually
        /// began updating is unreachable here; the gate below confines this branch to
        /// `UpdateTarget::Named` attempts, since Release and Named share one wire call; and the
        /// window is only the fraction of a second between this send and the first drain that
        /// follows it. The failure direction stays a lane that advances one attempt early, never
        /// one that wedges.
        rejects0: u64,
        /// What the core has reported for an addressed request (MoonBot 7.73 N6+); `None` when
        /// the coordinated command was sent instead, which reports nothing.
        addressed: Option<AddressedUpdate>,
    },
    /// The core has been observed leaving `Ready` (`conn_epoch` moved past `epoch0`) and has not
    /// yet been observed settled again. Settling decides the attempt from the build the core
    /// reports then: the client is kept across the core's restart, and the feed publishes a
    /// restarted process's build only once MoonProto has confirmed it, so no fresh client is
    /// needed to read it (`SessionManager::advance_in_flight_updates`).
    Waiting {
        target: UpdateTarget,
        from: Option<u32>,
        /// Letter paired with `from`, carried from `Sent`.
        from_suffix: Option<String>,
        epoch0: u64,
        sent_at: UpdateTime,
        /// Carried from `Sent`: a link that drops and returns to the SAME process still reports
        /// the request's stage, which is how a mere network drop is told from the update.
        addressed: Option<AddressedUpdate>,
    },
    /// The attempt reached a terminal outcome. A core in this phase is eligible to be enqueued
    /// again; [`eligible`] treats `Done` as though nothing were tracked for it.
    Done(CoreUpdateOutcome),
}

impl CoreUpdatePhase {
    /// A queued or running update owns the core until its outcome is known.
    pub fn is_live(&self) -> bool {
        match self {
            Self::Queued { .. } | Self::Sent { .. } | Self::Waiting { .. } => true,
            Self::Done(_) => false,
        }
    }
}

/// What the core has reported so far for one addressed update (MoonBot 7.73 N6+).
///
/// The request UID is generated by MoonProto on the feed thread, so the attempt learns it only
/// when `CoreData::core_update_sends` moves past `sends0` -- the same snapshot-and-compare the
/// `rejects0` and `epoch0` baselines use, and for the same reason: the store's UID can still be an
/// earlier attempt's when this one is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddressedUpdate {
    /// `CoreData::core_update_sends` read at the send.
    pub sends0: u64,
    /// This attempt's request UID, once the feed reported it.
    pub uid: Option<u64>,
    /// The latest stage the core reported for that UID. Never `Failed`: a failure closes the
    /// attempt.
    pub stage: Option<crate::feed::CoreUpdateStage>,
    /// The core answered with an empty error: the package is ready. Preparation can still fail.
    pub package_ready: bool,
}

impl AddressedUpdate {
    /// A request just handed to the feed, against the store's counter at that instant.
    pub fn sent(sends0: u64) -> Self {
        Self {
            sends0,
            uid: None,
            stage: None,
            package_ready: false,
        }
    }

    /// Whether the core has shown any sign of working on this request. A core that has started
    /// downloading or preparing is given the longer budget before it must leave `Ready`.
    pub fn is_working(&self) -> bool {
        self.stage.is_some() || self.package_ready
    }
}

/// How one update attempt ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreUpdateOutcome {
    /// The core came back on a different build than it left on, or a named attempt whose core
    /// reported the expected letter (see [`verified_outcome`]).
    Succeeded {
        from: Option<u32>,
        to: u32,
        /// Letter the core reported with `to`, if it reported one.
        ///
        /// `None` on a row written before this field existed, and when the client sent no letter.
        /// `Some("")` is a release letter and stays distinct from `None`.
        #[serde(default)]
        to_suffix: Option<String>,
    },
    /// A RELEASE attempt whose core came back on the SAME build it left on. This is a success for the queue --
    /// nothing is in flight on that IP once the core is back -- but a NEUTRAL outcome for the row,
    /// never rendered as a failure. It is also a deliberate, recorded deviation from a literal
    /// reading of "never two simultaneous updates on one IP": the invariant bought is exactly
    /// that, and a core that provably departed and returned has nothing in flight, regardless of
    /// whether the build changed. Stalling here would kill every bulk campaign at its first
    /// already-current core, and a plain release press on a whole scope cannot avoid selecting
    /// those.
    ///
    /// Also a named attempt whose core reported a letter other than the one requested,
    /// including when the number moved. That letter is `to_suffix`. There is no separate
    /// variant: an unknown outcome in `core_updates.json` would wipe the retained ring.
    Unchanged {
        version: u32,
        /// Letter the core reported. `None` on a row written before this field existed.
        #[serde(default)]
        to_suffix: Option<String>,
    },
    /// The core returned from the update, but the terminal could not establish which build it
    /// returned on. NOT a failure of the update and NOT `Unchanged` (which asserts a build; this
    /// asserts only that we could not tell).
    ///
    /// No longer produced: it closed the former `Verifying` phase, which respawned the client to
    /// read the build. Settling now reads the build on the kept client. The variant stays so the
    /// history rows earlier builds wrote still load and render.
    ///
    /// PERSISTENCE NOTE: `CoreUpdateOutcome` round-trips through `core_updates.json`
    /// (`config::CoreUpdateHistory`). An OLD file read by a NEW binary is safe -- serde resolves
    /// by name, no existing variant moved. A NEW file (containing this variant) read by an OLD
    /// binary is destructive: `serde_json` fails the whole document on an unknown variant and
    /// `CoreUpdateHistory::load` falls back to `Self::default()`, silently resetting the entire
    /// retained ring. Pre-existing behaviour for any variant addition to this enum; not mitigated
    /// here (per-record fault tolerance would need `Vec<serde_json::Value>` plus a hand-rolled
    /// second pass, far larger than the defect warrants).
    Unverified(UnverifiedReason),
    /// The attempt failed; see [`UpdateFailure`] for which way.
    Failed(UpdateFailure),
}

/// Outcome of an attempt whose core left and came back settled, reporting `to`.
///
/// Settling proves only that the connection left and came back -- an ordinary network reconnect
/// to the SAME process does that too. `restarted` is the stronger
/// proof: a different MoonBot process was observed answering since the command was sent (see
/// `AttemptMeta::restarts0`).
///
/// A named build may carry the same number as the release it replaces. When the core
/// reports a letter (`Some`), a Named attempt is installed only when `restarted` and that
/// letter equals [`UpdateTarget::expected_suffix`] (trimmed, ASCII case-insensitive). Anything
/// else, including a moved number or `Some("")`, is `Unchanged` carrying `to_suffix`. A missing
/// letter (`None`) keeps the older rule: a Named attempt that restarted onto an equal number is
/// installed. A Release attempt ignores the letter and compares numbers. A release asked for by
/// number that lands on any other number, after a restart or on a moved number, is
/// `Failed(WrongRelease)`.
///
/// Args:
///     target: What this attempt asked the core to install.
///     from: Build reported before the attempt.
///     to: Build the core reported on settling.
///     to_suffix: Letter reported with `to`. `None` and `Some("")` stay distinct.
///     restarted: Whether a different MoonBot process answered since the command was sent.
///
/// Returns:
///     `Succeeded` when the attempt installed, otherwise `Unchanged` with the reported letter.
pub fn verified_outcome(
    target: &UpdateTarget,
    from: Option<u32>,
    to: u32,
    to_suffix: Option<&str>,
    restarted: bool,
) -> CoreUpdateOutcome {
    let carried = to_suffix.map(str::to_string);
    // A link that returned to the SAME process on the same build is no install at all: it stays
    // the release path's `Unchanged` below, never a wrong release.
    if let UpdateTarget::ReleaseVersion(wanted) = target {
        if to != *wanted && (restarted || from != Some(to)) {
            return CoreUpdateOutcome::Failed(UpdateFailure::WrongRelease {
                wanted: *wanted,
                landed: to,
            });
        }
    }
    if let (UpdateTarget::Named(_), Some(reported)) = (target, to_suffix) {
        let expected = target.expected_suffix().unwrap_or("");
        if restarted && reported.trim().eq_ignore_ascii_case(expected) {
            return CoreUpdateOutcome::Succeeded {
                from,
                to,
                to_suffix: carried,
            };
        }
        return CoreUpdateOutcome::Unchanged {
            version: to,
            to_suffix: carried,
        };
    }
    let installed_same_number = restarted && matches!(target, UpdateTarget::Named(_));
    if from == Some(to) && !installed_same_number {
        CoreUpdateOutcome::Unchanged {
            version: to,
            to_suffix: carried,
        }
    } else {
        CoreUpdateOutcome::Succeeded {
            from,
            to,
            to_suffix: carried,
        }
    }
}

/// Why an attempt could not establish the core's post-update build.
///
/// Read from history only: both reasons belonged to the former `Verifying` respawn, which no build
/// since moonproto `5a50fe07` runs. Kept so the rows earlier builds wrote still deserialize.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnverifiedReason {
    /// `SessionManager::reconnect` declined the respawn -- the core is absent from the current
    /// configuration, or its server or group is inactive.
    RespawnUnavailable,
    /// The respawn was issued but no fresh connection epoch, Ready status and build arrived
    /// within its two-minute bound.
    RespawnTimedOut,
}

/// Why one update attempt failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateFailure {
    /// Nothing was sent, so nothing is in flight on that IP, and the lane advances:
    /// `send_core_cmd` returned `Err`, or the feed reported that it could not hand an addressed
    /// request to the core (`FeedMsg::CoreUpdateSent(Err)`, e.g. the stale gate dropping it with a
    /// lost link).
    NotSent,
    /// The core never left `Ready` within [`SEND_TO_DROP_TIMEOUT_MS`] of the command being sent
    /// (or [`DROP_TO_READY_TIMEOUT_MS`] for an addressed update the core reported working on).
    /// This cannot prove the core did not start an update this simply failed to observe, and
    /// assuming otherwise is how two updates land on one IP -- so the lane STALLS.
    NeverDropped,
    /// The core was never sent anything: it was not `Ready` at pop time and stayed that way for
    /// at least [`SEND_TO_DROP_TIMEOUT_MS`], measured from ENQUEUE rather than from a send, since
    /// none was ever made. Distinct from [`Gone`](Self::Gone) (vanished from the configuration)
    /// and from [`NeverDropped`](Self::NeverDropped) (the command WAS sent and the core never
    /// departed) -- the audit log must not conflate three different stories. The lane STALLS.
    NotReady,
    /// The core left `Ready` and never came back settled within [`DROP_TO_READY_TIMEOUT_MS`] of
    /// the send. The lane STALLS.
    Timeout,
    /// The core's endpoint became unknown (`None`) by the time its turn came up, or the core
    /// vanished from configuration entirely while an update was in flight for it. The lane
    /// advances -- nothing is in flight for a core that no longer has an address.
    Gone,
    /// The application quit gracefully while this attempt was still in flight; see
    /// [`SessionManager::abandon_core_updates`].
    Abandoned,
    /// The core answered the sent command with [`crate::feed::CORE_UPDATE_REJECT_CODE`]: it
    /// refused the TARGET (the version name did not exist on that build's update channel), so
    /// nothing was started and nothing is in flight on that IP. The lane ADVANCES -- contrast with
    /// [`NeverDropped`](Self::NeverDropped), which is untouched and stays for genuine silence,
    /// where the terminal cannot prove the core did not start an update it simply failed to
    /// observe. See the PERSISTENCE NOTE on [`CoreUpdateOutcome::Unverified`] above: this variant
    /// carries the same round-trip hazard as any other addition to this enum, not mitigated here.
    Rejected,
    /// An addressed update (MoonBot 7.73 N6+) failed on the core, which said why: its answer to
    /// the request carried an error, or its reported stage became `Failed`. The core kept running,
    /// so nothing is in flight on that IP and the lane ADVANCES. The text is the core's own.
    /// Same PERSISTENCE NOTE as [`CoreUpdateOutcome::Unverified`].
    CoreError(String),
    /// The core's updater answered a named build with `Version not found`: the MoonBot server has
    /// no build of that name (`feed::is_core_update_version_not_found`). Nothing started; the lane
    /// ADVANCES, exactly as for [`Rejected`](Self::Rejected). Same PERSISTENCE NOTE as
    /// [`CoreUpdateOutcome::Unverified`]. `name` is the build the attempt asked for.
    VersionNotFound { name: String },
    /// A release asked for by number ([`UpdateTarget::ReleaseVersion`]) that the core already
    /// runs or has passed: nothing was sent, since MoonBot's server keeps only the current
    /// release and no older one can be installed. The lane advances.
    AlreadyOnRelease { wanted: u32, running: u32 },
    /// A release asked for by number while the core reports a different release package prepared,
    /// or none (`prepared: None`): nothing was sent, since the core can install only the release it
    /// prepared. The lane advances.
    ReleaseNotPrepared { wanted: u32, prepared: Option<u32> },
    /// A release asked for by number on a core that does not report its prepared package: the
    /// ordinary release update was sent and the core came back on `landed`, not on `wanted`.
    WrongRelease { wanted: u32, landed: u32 },
}

/// What to do with a release asked for by number, decided per core just before the send.
///
/// Args:
///     wanted: The typed release, `version * 100`.
///     running: The build the core runs now.
///     prepared: The core's prepared release package (`Some(0)` none, `None` not reported).
///
/// Returns:
///     `None` to send the ordinary release update, or the failure that closes the attempt unsent.
pub fn release_version_refusal(
    wanted: u32,
    running: Option<u32>,
    prepared: Option<u32>,
) -> Option<UpdateFailure> {
    if let Some(running) = running.filter(|running| *running >= wanted) {
        return Some(UpdateFailure::AlreadyOnRelease { wanted, running });
    }
    if prepared == Some(wanted) {
        return None;
    }
    prepared.map(|prepared| UpdateFailure::ReleaseNotPrepared {
        wanted,
        prepared: (prepared > 0).then_some(prepared),
    })
}

/// One closed row of update history.
///
/// Kept independent of any live core or session: [`UpdateFailure::Gone`] is an explicitly
/// supported outcome, so a record can outlive the core it describes, and every field a later
/// reader needs is snapshotted here rather than resolved from current state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreUpdateRecord {
    #[serde(default)]
    pub core: CoreId,
    /// The core's configured display name, snapshotted at ENQUEUE and never re-resolved at read
    /// time: by the time a record is written the core may be gone from configuration (a
    /// `Failed(Gone)` row, or one written after the core was removed mid-campaign), and an audit
    /// row that cannot name its own core is not an audit row. This is user DATA carried through,
    /// not a UI string -- `moon-core` still produces no localized text here.
    #[serde(default)]
    pub core_name: String,
    /// Address of the lane this attempt ran on. Deliberately NOT an `Option`: a record only ever
    /// exists for a core that passed [`eligible`], and an eligible core has a known endpoint. Do
    /// not widen this back to `Option<IpAddr>` -- there is no code path that produces a record for
    /// a core without one.
    pub lane_addr: IpAddr,
    /// Baseline build the core reported before this attempt, independent of `outcome` -- a failed
    /// row still needs to say "from which version" it was failing to move. For an attempt that
    /// never reached `Sent`, this is the core's `server_version` at enqueue rather than at send,
    /// since there was no send to capture it at.
    #[serde(default)]
    pub from: Option<u32>,
    /// Letter paired with [`Self::from`]. Captured at send, or at enqueue when the attempt never
    /// reached `Sent`. `None` on a row written before this field existed.
    #[serde(default)]
    pub from_suffix: Option<String>,
    #[serde(default)]
    pub started_ms: i64,
    #[serde(default)]
    pub ended_ms: i64,
    pub target: UpdateTarget,
    pub outcome: CoreUpdateOutcome,
}

/// Typed result of a bulk enqueue, so the UI can word the outcome without re-deriving it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UpdateEnqueueReport {
    pub accepted: usize,
    pub skipped_offline: usize,
    pub skipped_already: usize,
    /// Cores that already report the named build the press asked for, so updating them would only
    /// download it again and restart them. Known only at the press: the counts shown before it are
    /// worded without a target.
    pub skipped_current: usize,
}

/// Fleet-wide totals over every tracked update attempt, for a footer that must be readable
/// without expanding a single server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UpdateFleetSummary {
    pub updating: usize,
    pub queued: usize,
    pub failed: usize,
    pub done: usize,
    pub lanes_stalled: usize,
}
