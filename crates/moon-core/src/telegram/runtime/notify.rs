//! Notification sender and the durable outbox it drains.
//!
//! The thread owns its own Bot API client, so a Telegram rate-limit wait never stalls command
//! polling. A message stays in the on-disk outbox until Telegram accepts it, or until the sender
//! drops it for a reason that will not change on retry. A timeout or a transport error is retried:
//! a rare duplicate is preferred to a lost notification. After `send_html` returns `Ok`, this
//! process does not send that id again; only the durable receipt is retried. A restart can still
//! replay a row whose receipt never landed. Full snapshots are coalesced across the drain.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::telegram::api::{ApiError, BotApi, is_permanent_bad_request, is_unreachable_chat};
use crate::telegram::notify::receipts;
use crate::telegram::notify::{AutoReport, AutoRow, CardKey, NotifyFile, Pending};
use crate::telegram::reply::{TELEGRAM_MESSAGE_UTF16_LIMIT, utf16_len};

mod photo;
pub(crate) use photo::drop_chart;
pub use photo::{chart_spool_dir, push_photo};

/// Minimum gap between two successful sends to one private chat.
const CHAT_GAP_PRIVATE: Duration = Duration::from_secs(1);
/// Minimum gap between two successful sends to a group or channel (a negative chat id).
const CHAT_GAP_GROUP: Duration = Duration::from_secs(3);
/// First extra wait after a retryable failure, on top of the wait `BotApi::post` already honored.
const CHAT_BACKOFF_START: Duration = Duration::from_secs(5);
/// Longest extra wait after repeated retryable failures for one chat.
const CHAT_BACKOFF_CAP: Duration = Duration::from_secs(600);
/// Successful sends recorded inside one rolling second, across every chat.
const GLOBAL_PER_SECOND: usize = 25;
/// Width of the global send window.
const GLOBAL_WINDOW: Duration = Duration::from_secs(1);
/// Idle and pace waits. Shutdown is observed at least this often.
const WAIT_SLICE: Duration = Duration::from_millis(500);
/// How long a queued redraw of a menu screen stays worth sending, in seconds.
const REDRAW_TTL_SECS: u64 = 60;

/// Whether `row` is a redraw queued longer ago than [`REDRAW_TTL_SECS`].
fn redraw_outlived(row: &Pending, now_utc: u64) -> bool {
    let queued = u64::try_from(row.created_utc).unwrap_or(0);
    row.redraw.is_some() && now_utc.saturating_sub(queued) > REDRAW_TTL_SECS
}

/// In-memory copy of one notifications file. Every enqueue, ack, and chat edit is saved before
/// it returns.
///
/// `file` is public so a host can edit paired chats on this same document. A chat edit is
/// persisted by [`Self::update`] before that call returns. Direct enqueues use clone-save-commit;
/// notification batches and delivery receipts append typed journal records and are folded into
/// the next full snapshot.
/// `allowed` is process memory only: [`NotifyFile::save`] does not write it.
pub struct NotifyStore {
    /// On-disk document. Missing until the first successful save.
    pub path: PathBuf,
    /// Settings, ledger and outbox. Rows retain FIFO order within each chat.
    pub file: NotifyFile,
    /// Who may receive a queued row. `None` until the owner thread publishes.
    ///
    /// A chat mapped to `None` is the owner and may see any core. A chat mapped to
    /// `Some(set)` is a viewer limited to that set. A chat absent from a published
    /// map is unpaired. Not part of the on-disk document.
    pub allowed: Option<BTreeMap<i64, Option<BTreeSet<u64>>>>,
    /// Rung after every saved change so the sender drains it at once instead of on its next poll.
    pub wake: Arc<NotifyWake>,
    /// Receipt writes serialize separately from the owner-thread document.
    journal: Arc<Mutex<receipts::Journal>>,
    /// Disclosure scan already completed for this queue revision and visibility map.
    purged: Option<PurgeStamp>,
    /// Full snapshots are coalesced while incremental owner and delivery records remain durable.
    checkpoint_at: Instant,
}

/// Pairing, grants and queued-row changes are the only inputs to the revocation scan.
#[derive(PartialEq, Eq)]
struct PurgeStamp {
    revision: u64,
    plans: BTreeMap<i64, (BTreeSet<u64>, bool)>,
}

/// Wakes the sender thread: a generation counter bumped on every outbox change and on stop.
///
/// The sender reads the generation BEFORE it snapshots the outbox and waits only while it is
/// unchanged, so a change landing between the snapshot and the wait is never missed.
#[derive(Debug, Default)]
pub struct NotifyWake {
    generation: Mutex<u64>,
    changed: Condvar,
}

impl NotifyWake {
    /// Record a change and wake every waiter.
    pub fn bump(&self) {
        let mut generation = self.lock();
        *generation = generation.wrapping_add(1);
        drop(generation);
        self.changed.notify_all();
    }

    /// The current generation, to hand to [`Self::wait_past`].
    pub fn generation(&self) -> u64 {
        *self.lock()
    }

    /// Block up to `timeout` while the generation is still `seen`.
    ///
    /// Returns:
    ///     `true` when the generation moved, `false` on timeout.
    pub fn wait_past(&self, seen: u64, timeout: Duration) -> bool {
        let guard = self.lock();
        let (guard, _) = self
            .changed
            .wait_timeout_while(guard, timeout, |generation| *generation == seen)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard != seen
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, u64> {
        self.generation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl NotifyStore {
    /// Load `path`. A missing file is an empty document and is not created.
    ///
    /// Args:
    ///     path: Notifications file. The atomic writer creates its parent on the first save.
    ///
    /// Returns:
    ///     A store whose outbox is the file order.
    ///
    /// Errors:
    ///     The path is unreadable, or the body is not a [`NotifyFile`]. The file is left as it was.
    pub fn open(path: PathBuf) -> anyhow::Result<Self> {
        let mut file = NotifyFile::load_snapshot(&path)?;
        let receipt_bytes = receipts::replay(&path, &mut file)?;
        let journal = Arc::new(Mutex::new(receipts::Journal {
            bytes: receipt_bytes,
            sequence: file.ack_sequence,
        }));
        let store = Self {
            path,
            file,
            allowed: None,
            wake: Arc::default(),
            journal,
            purged: None,
            checkpoint_at: Instant::now(),
        };
        store.sweep_charts();
        Ok(store)
    }

    /// Replace the in-memory allow map when `next` differs from the published one.
    ///
    /// The first call publishes. A later call that builds the same map does not
    /// assign. This does not write the file.
    ///
    /// Args:
    ///     next: Chat id to that chat's grant. `None` is the owner (any core).
    ///         `Some(set)` is a viewer's visible cores.
    pub fn publish_allowed(&mut self, next: BTreeMap<i64, Option<BTreeSet<u64>>>) {
        if self.allowed.as_ref() == Some(&next) {
            return;
        }
        self.allowed = Some(next);
    }

    /// Append one HTML notification and save it before returning.
    ///
    /// A body longer than 4096 UTF-16 units is refused: this method logs the chat id and the
    /// length, writes nothing, and returns `Ok(())`. Renderers already bound every card. Cutting
    /// the body here would split a tag. `chat` does not have to be paired yet; the sender drops
    /// an unpaired chat when it reaches the row.
    ///
    /// Args:
    ///     chat: Destination chat id.
    ///     html: Telegram HTML. Taken by value because the store keeps the accepted copy.
    ///     cores: Cores the message discloses. `None` is a legacy row. `Some([])`
    ///         discloses no core.
    ///     now_utc: Unix seconds stored on the row. This method does not read the clock.
    ///
    /// Returns:
    ///     `Ok(())` after the atomic save, and also when the body was refused and nothing was
    ///     written. A save error leaves the in-memory outbox unchanged.
    ///
    /// Errors:
    ///     Serialization or the atomic write failed.
    pub fn enqueue(
        &mut self,
        chat: i64,
        html: String,
        cores: Option<Vec<u64>>,
        now_utc: i64,
    ) -> anyhow::Result<()> {
        let mut next = self.file.clone();
        if !push_outbox(&mut next, chat, html, cores, now_utc) {
            return Ok(());
        }
        next.save(&self.path)?;
        self.file = next;
        self.clear_receipts();
        self.wake.bump();
        Ok(())
    }

    /// Apply `edit` to a clone and save it before the in-memory file changes.
    ///
    /// Args:
    ///     edit: Mutation of the next document. Its return value is this method's return value.
    ///
    /// Returns:
    ///     Whatever `edit` returned, after the atomic save.
    ///
    /// Errors:
    ///     Serialization or the atomic write failed. The in-memory file is then unchanged.
    pub fn update<R>(&mut self, edit: impl FnOnce(&mut NotifyFile) -> R) -> anyhow::Result<R> {
        let mut next = self.file.clone();
        let result = edit(&mut next);
        next.save(&self.path)?;
        self.file = next;
        self.clear_receipts();
        self.wake.bump();
        Ok(result)
    }

    /// Synchronize the caller's typed notification patch, then apply it in place.
    /// Normal updates neither clone nor diff the stored document. During receipt contention,
    /// preserve the existing snapshot fallback rather than waiting for a writer that needs this
    /// store mutex to publish its receipt. Failed writes leave the document unchanged.
    pub fn update_notifications(
        &mut self,
        update: crate::telegram::notify::NotificationUpdate,
    ) -> anyhow::Result<()> {
        if update.is_empty() {
            return Ok(());
        }
        let journal = Arc::clone(&self.journal);
        let guard = match journal.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(error)) => Some(error.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        };
        if let Some(mut guard) = guard {
            let sequence = guard
                .sequence
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("notification journal sequence exhausted"))?;
            guard.bytes = receipts::append_update(&self.path, guard.bytes, sequence, &update)?;
            guard.sequence = sequence;
            update.apply(&mut self.file)?;
            self.file.ack_sequence = sequence;
        } else {
            let mut next = self.file.clone();
            update.apply(&mut next)?;
            next.save(&self.path)?;
            self.file = next;
            self.checkpoint_at = Instant::now();
            self.clear_receipts();
        }
        self.wake.bump();
        Ok(())
    }

    /// Scan disclosures only after pairing, grants or queued payloads changed. A failed save
    /// leaves the previous stamp so the owner retries the purge on its next tick.
    pub fn purge_disallowed(
        &mut self,
        plans: BTreeMap<i64, (BTreeSet<u64>, bool)>,
    ) -> anyhow::Result<usize> {
        let next = PurgeStamp {
            revision: self.file.outbox.revision(),
            plans,
        };
        if self.purged.as_ref() == Some(&next) {
            return Ok(0);
        }
        let removed = purge_outbox_where(self, |row| {
            next.plans
                .get(&row.chat)
                .is_none_or(|(visible, keep_unknown)| {
                    cores_kept(&row.cores, visible, *keep_unknown)
                })
        })?;
        self.purged = Some(next);
        Ok(removed)
    }

    /// Coalesce a drained batch into one snapshot. Until this succeeds, receipts alone retain
    /// every ack durably; retrying a failed checkpoint never sends accepted bodies again.
    pub(super) fn checkpoint(&mut self) -> anyhow::Result<()> {
        let dirty = match self.journal.try_lock() {
            Ok(journal) => journal.bytes != 0,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner().bytes != 0,
            Err(std::sync::TryLockError::WouldBlock) => false,
        };
        if dirty {
            self.file.save(&self.path)?;
            self.checkpoint_at = Instant::now();
            self.clear_receipts();
        }
        Ok(())
    }

    /// Clear the journal only after publishing a snapshot with its receipt cursor. A failed
    /// cleanup is harmless: replay skips its prefix, and later edits retry the cleanup.
    fn clear_receipts(&mut self) {
        // Never wait for receipt I/O under the store lock: the writer takes that lock only
        // after its fsync, while still owning the journal to commit receipts in sequence.
        let mut journal = match self.journal.try_lock() {
            Ok(journal) => journal,
            Err(std::sync::TryLockError::Poisoned(error)) => error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        };
        if journal.bytes == 0 || journal.sequence > self.file.ack_sequence {
            return;
        }
        match receipts::clear(&self.path) {
            Ok(()) => journal.bytes = 0,
            Err(error) => log::warn!("telegram receipt cleanup deferred: {error}"),
        }
    }

    /// Drop chats that are no longer paired. Outbox rows stay so the sender can ack them.
    ///
    /// Args:
    ///     paired: Chat ids that remain authorized. A chat absent from this slice is removed.
    ///
    /// Returns:
    ///     How many chat entries were removed. Zero means the file was not rewritten.
    ///
    /// Errors:
    ///     The save failed. The in-memory chats are then unchanged.
    pub fn forget_unpaired(&mut self, paired: &[i64]) -> anyhow::Result<usize> {
        if self.file.chats.keys().all(|chat| paired.contains(chat)) {
            return Ok(0);
        }
        self.update(|file| {
            let before = file.chats.len();
            file.chats.retain(|chat, _| paired.contains(chat));
            before.saturating_sub(file.chats.len())
        })
    }
}

/// Append one HTML notification without saving.
///
/// A body longer than [`TELEGRAM_MESSAGE_UTF16_LIMIT`] UTF-16 units is not appended. This
/// function logs the chat id and the length at error level and leaves `file` unchanged, including
/// `next_id`. Renderers already bound every card. Cutting the body here would split a tag. A
/// caller that also edits the ledger saves the document itself, so an accepted row and the ledger
/// move in one write.
///
/// Args:
///     file: Document to append to. `next_id` advances by one only when the row is accepted.
///     chat: Destination chat id.
///     html: Telegram HTML. Taken by value because the file keeps the accepted copy.
///     cores: Cores the message discloses. `None` is a legacy row. `Some([])`
///         discloses no core.
///     now_utc: Unix seconds stored on the row. This function does not read the clock.
///
/// Returns:
///     `true` when the row was appended. `false` when the body was refused.
pub fn push_outbox(
    file: &mut NotifyFile,
    chat: i64,
    html: String,
    cores: Option<Vec<u64>>,
    now_utc: i64,
) -> bool {
    push_row(file, chat, html, cores, None, now_utc)
}

/// [`push_outbox`] for a trade card, naming the trade when the chat waits to fill its dollar
/// value in: the sender records the accepted message against it.
///
/// Args:
///     file: Document to append to.
///     chat: Destination chat id.
///     html: The card.
///     cores: Cores the card discloses.
///     card: The trade, when [`crate::telegram::notify::NotifyLedger::cards`] waits for it.
///     now_utc: Unix seconds stored on the row.
///
/// Returns:
///     `true` when the row was appended. `false` when the body was refused.
pub fn push_trade_card(
    file: &mut NotifyFile,
    chat: i64,
    html: String,
    cores: Option<Vec<u64>>,
    card: Option<CardKey>,
    now_utc: i64,
) -> bool {
    let pushed = push_row(file, chat, html, cores, None, now_utc);
    if let Some(row) = file.outbox.last_mut().filter(|_| pushed) {
        row.card = card;
    }
    pushed
}

/// Queue an edit of a message already in the chat: the sender replaces its text with `html`.
///
/// Args:
///     file: Document to append to.
///     chat: Chat the message is in.
///     message: The message to edit.
///     html: Its new text, held to the plain-message cap.
///     cores: Cores the new text discloses.
///     now_utc: Unix seconds stored on the row.
///
/// Returns:
///     `true` when the row was appended. `false` when the body was refused.
pub fn push_edit(
    file: &mut NotifyFile,
    chat: i64,
    message: i64,
    html: String,
    cores: Option<Vec<u64>>,
    now_utc: i64,
) -> bool {
    // Validate before removing the previous edit: refusal must preserve its pending message.
    if utf16_len(&html) <= TELEGRAM_MESSAGE_UTF16_LIMIT {
        file.outbox.supersede_edit(chat, message);
    }
    let pushed = push_row(file, chat, html, cores, None, now_utc);
    if let Some(row) = file.outbox.last_mut().filter(|_| pushed) {
        row.edit = Some(message);
    }
    pushed
}

/// Queue a redraw of a screen the bot already shows: the message is replaced with `html` and its
/// buttons with `keyboard`. A redraw of the same message still queued is dropped first — only the
/// newest picture of a screen is worth sending. The row names no core: a screen is the owner's.
///
/// Args:
///     file: Document to append to.
///     chat: Chat the message is in.
///     message: The message to redraw.
///     html: The screen's rich-message HTML.
///     keyboard: The screen's buttons.
///     now_utc: Unix seconds stored on the row.
///
/// Returns:
///     `true` when the row was appended. `false` when the body was refused.
pub fn push_redraw(
    file: &mut NotifyFile,
    chat: i64,
    message: i64,
    html: String,
    keyboard: crate::telegram::api::ReplyMarkup,
    now_utc: i64,
) -> bool {
    drop_redraws(file, chat, message);
    let pushed = push_row(file, chat, html, None, None, now_utc);
    if let Some(row) = file.outbox.last_mut().filter(|_| pushed) {
        row.edit = Some(message);
        row.redraw = Some(keyboard);
    }
    pushed
}

/// Drop the redraws of `message` still queued: the screen it shows was just answered by a press,
/// and an older picture sent after that answer would put the press's screen back.
///
/// Returns:
///     How many rows were removed. The file is not saved; the caller writes it.
pub fn drop_redraws(file: &mut NotifyFile, chat: i64, message: i64) -> usize {
    let before = file.outbox.len();
    file.outbox
        .retain(|row| !(row.chat == chat && row.edit == Some(message) && row.redraw.is_some()));
    before - file.outbox.len()
}

/// Append one automatic report without saving. A kind that replaces its previous report
/// ([`AutoReport::replaces_previous`]) also drops its report still queued for `chat`: only the
/// newest total is worth sending.
///
/// The 4096-unit cap of [`push_outbox`] does not apply: a rich message has its own, larger
/// limits, which the renderer already checked (`moon_tg::report::rich_message_fits`).
///
/// Args:
///     file: Document to append to.
///     chat: Destination chat id.
///     html: Rich-message HTML of the report.
///     cores: Cores the report discloses.
///     auto: The report's kind and buttons.
///     now_utc: Unix seconds stored on the row.
///
/// Returns:
///     `true`: the row is always appended.
pub fn push_auto_report(
    file: &mut NotifyFile,
    chat: i64,
    html: String,
    cores: Option<Vec<u64>>,
    auto: AutoRow,
    now_utc: i64,
) -> bool {
    let kind = auto.kind;
    if kind.replaces_previous() {
        file.outbox
            .retain(|row| row.chat != chat || row.auto.as_ref().is_none_or(|a| a.kind != kind));
    }
    push_row(file, chat, html, cores, Some(auto), now_utc)
}

/// [`push_outbox`] with an optional automatic-report part; only a plain row is held to the
/// plain-message cap.
fn push_row(
    file: &mut NotifyFile,
    chat: i64,
    html: String,
    cores: Option<Vec<u64>>,
    auto: Option<AutoRow>,
    now_utc: i64,
) -> bool {
    let checked = match auto {
        Some(_) => Ok(html),
        None => accept_notification_html(html),
    };
    let html = match checked {
        Ok(html) => html,
        Err(len) => {
            log::error!(
                "telegram notification for chat {chat} refused: {len} utf-16 units exceeds {TELEGRAM_MESSAGE_UTF16_LIMIT}"
            );
            return false;
        }
    };
    let id = file.next_id;
    file.next_id = file.next_id.saturating_add(1);
    file.outbox.push(Pending {
        id,
        chat,
        html,
        created_utc: now_utc,
        cores,
        auto,
        card: None,
        edit: None,
        redraw: None,
        photo: None,
    });
    true
}

/// Drop outbox rows for `chat` that disclose a core the chat can no longer see.
///
/// [`cores_kept`] decides each row. The file is not saved; the caller writes it.
/// `next_id` is left alone.
///
/// Args:
///     file: Document whose outbox is filtered in place.
///     chat: Chat whose rows are considered. Other chats stay.
///     visible: Core ids this chat may still be told about.
///     keep_unknown: Whether a row with `cores: None` stays.
///
/// Returns:
///     How many rows were removed.
pub fn purge_outbox(
    file: &mut NotifyFile,
    chat: i64,
    visible: &BTreeSet<u64>,
    keep_unknown: bool,
) -> usize {
    let before = file.outbox.len();
    file.outbox
        .retain(|row| row.chat != chat || cores_kept(&row.cores, visible, keep_unknown));
    before.saturating_sub(file.outbox.len())
}

/// Whether a row that discloses `cores` may stay for a chat that can see `visible`.
///
/// `Some(ids)` stays when every id is in `visible`, so `Some([])` always stays.
/// `None` stays only when `keep_unknown` is true.
///
/// Args:
///     cores: Disclosure on the row. `None` was stored before cores were recorded.
///     visible: Core ids the chat may still be told about.
///     keep_unknown: Whether a row with unknown cores stays.
///
/// Returns:
///     `true` when the row stays.
pub fn cores_kept(cores: &Option<Vec<u64>>, visible: &BTreeSet<u64>, keep_unknown: bool) -> bool {
    match cores {
        Some(ids) => ids.iter().all(|core| visible.contains(core)),
        None => keep_unknown,
    }
}

/// Drop outbox rows `keep` rejects, and save only when at least one would go.
///
/// The initial scan borrows the current outbox. When a row would go, [`NotifyStore::update`]
/// filters a clone and saves it before replacing the document. `keep` runs again on that
/// clone, so it must not depend on earlier calls.
///
/// Args:
///     store: Notifications file.
///     keep: `true` when the row stays.
///
/// Returns:
///     How many rows the save removed. Zero means the file was not rewritten.
///
/// Errors:
///     The save failed. The in-memory outbox is then unchanged. `allowed` is
///     left as it was either way, because [`NotifyStore::update`] replaces only
///     the document.
pub fn purge_outbox_where(
    store: &mut NotifyStore,
    keep: impl Fn(&Pending) -> bool,
) -> anyhow::Result<usize> {
    if !store.file.outbox.iter().any(|row| !keep(row)) {
        return Ok(0);
    }
    let photos: Vec<String> = store
        .file
        .outbox
        .iter()
        .filter(|row| !keep(row))
        .filter_map(|row| row.photo.clone())
        .collect();
    let removed = store.update(|file| {
        let before = file.outbox.len();
        file.outbox.retain(|row| keep(row));
        before.saturating_sub(file.outbox.len())
    })?;
    for photo in photos {
        store.drop_chart(&photo);
    }
    Ok(removed)
}

/// Synchronize one receipt outside the document mutex, then publish its ledger and row removal.
/// The journal lock spans both phases so concurrent receipts cannot commit out of sequence.
fn durable_ack(
    store: &Mutex<NotifyStore>,
    id: u64,
    chat: i64,
    replaced: Option<(AutoReport, i64)>,
    card: Option<(CardKey, i64)>,
) -> anyhow::Result<Option<i64>> {
    ack_with(store, id, chat, replaced, card, receipts::append)
}

/// The receipt transaction with an injectable writer, allowing tests to pause exactly at disk
/// I/O and prove that owner ticks and settings saves remain independent of that I/O.
fn ack_with(
    store: &Mutex<NotifyStore>,
    id: u64,
    chat: i64,
    replaced: Option<(AutoReport, i64)>,
    card: Option<(CardKey, i64)>,
    write: impl FnOnce(&Path, u64, &receipts::Receipt) -> anyhow::Result<u64>,
) -> anyhow::Result<Option<i64>> {
    let replaced = replaced.filter(|(kind, _)| kind.replaces_previous());
    let (path, journal) = {
        let guard = lock_store(store);
        if replaced.is_none() && card.is_none() && guard.file.outbox.by_id(id).is_none() {
            return Ok(None);
        }
        (guard.path.clone(), Arc::clone(&guard.journal))
    };
    let mut journal = journal
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let receipt = receipts::Receipt {
        sequence: journal
            .sequence
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("notification receipt sequence exhausted"))?,
        id,
        chat,
        replaced,
        card,
    };
    journal.bytes = write(&path, journal.bytes, &receipt)?;
    journal.sequence = receipt.sequence;
    let mut guard = lock_store(store);
    let (previous, photo) = receipt.apply(&mut guard.file);
    if let Some(photo) = photo {
        guard.drop_chart(&photo);
    }
    Ok(previous)
}

/// Accept `html` when it fits the Bot API text limit.
///
/// Args:
///     html: Body about to be stored.
///
/// Returns:
///     The same body when its UTF-16 length is at most [`TELEGRAM_MESSAGE_UTF16_LIMIT`].
///
/// Errors:
///     The UTF-16 length, when the body is longer. The body is not shortened.
fn accept_notification_html(html: String) -> Result<String, usize> {
    let len = utf16_len(&html);
    if len <= TELEGRAM_MESSAGE_UTF16_LIMIT {
        Ok(html)
    } else {
        Err(len)
    }
}

/// What the loaded row is allowed to do on this pass.
#[derive(Debug)]
enum Held {
    /// Acked by a previous pass, or never present.
    Missing,
    /// The allow map has not been published. The row stays and is not acked.
    Waiting,
    /// The chat is absent from the published map, so the row will be dropped.
    Unpaired,
    /// The published map does not allow this row's cores. The row will be dropped.
    Revoked,
    /// The row to send: its HTML, and the automatic-report, card and edit parts it carries.
    Ready(Box<Pending>),
}

/// What Telegram accepted for one row, kept until its ack lands.
#[derive(Clone, Copy, Default)]
struct Accepted {
    /// The automatic report's kind and message id, when the row is one.
    auto: Option<(AutoReport, i64)>,
    /// The trade card's trade and message id, when the chat waits for its dollar value.
    card: Option<(CardKey, i64)>,
}

/// Start the sender. [`super::TelegramService::stop`] joins the handle.
///
/// Args:
///     api: Independent notification transport sharing only the bot's explicit flood deadline.
///     alive: Service liveness. Dropping it ends the loop and interrupts `BotApi` waits.
///     store: Shared outbox. Enqueue and ack both take this mutex.
///
/// Returns:
///     The `telegram-notify` thread.
///
/// Panics:
///     The operating system refused to spawn the thread.
pub(crate) fn spawn_sender(
    api: BotApi,
    alive: Weak<()>,
    store: Arc<Mutex<NotifyStore>>,
) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name("telegram-notify".into())
        .spawn(move || run_sender(api, alive, store))
        .expect("spawn telegram-notify")
}

/// Drain the outbox until `alive` is dropped.
///
/// Entries already in the file are sent in file order. A chat that is inside its gap or backoff
/// is skipped so a later chat can proceed; a later row for that same chat waits behind it.
/// `BotApi::post` honors `retry_after`. A retryable failure doubles that chat's extra wait,
/// from five seconds up to ten minutes, and leaves the row in the outbox. A successful send
/// clears the extra wait. After `send_html` returns `Ok`, the id stays in memory until the ack
/// save lands. A later pass retries that ack, starting the extra wait again at five seconds when
/// the ack save fails, and does not send the body again.
fn run_sender(mut api: BotApi, alive: Weak<()>, store: Arc<Mutex<NotifyStore>>) {
    api.set_liveness(alive.clone());
    let (store_path, wake) = {
        let store = lock_store(&store);
        (store.path.clone(), Arc::clone(&store.wake))
    };
    let mut last_sent: HashMap<i64, Instant> = HashMap::new();
    let mut ready_at: HashMap<i64, Instant> = HashMap::new();
    let mut backoff: HashMap<i64, Duration> = HashMap::new();
    let mut sent_at: VecDeque<Instant> = VecDeque::new();
    // Ids Telegram accepted and not yet acked, with what each one records on its ack.
    let mut delivered: HashMap<u64, Accepted> = HashMap::new();
    let mut stale: Vec<(i64, i64)> = Vec::new();

    while alive.upgrade().is_some() {
        {
            let mut guard = lock_store(&store);
            let large = match guard.journal.try_lock() {
                Ok(journal) => journal.bytes >= 1_048_576,
                Err(std::sync::TryLockError::Poisoned(error)) => {
                    error.into_inner().bytes >= 1_048_576
                }
                Err(std::sync::TryLockError::WouldBlock) => false,
            };
            if guard.checkpoint_at.elapsed() >= Duration::from_secs(60) || large {
                if let Err(error) = guard.checkpoint() {
                    log::warn!("telegram notify checkpoint deferred: {error}");
                }
            }
        }
        // Read before the snapshot: a change after this point moves it and cuts the wait short.
        let seen = wake.generation();
        let pending = snapshot(&store);
        if pending.is_empty() {
            if let Err(error) = lock_store(&store).checkpoint() {
                log::warn!("telegram notify checkpoint deferred: {error}");
            }
            last_sent.clear();
            ready_at.clear();
            backoff.clear();
            delivered.clear();
            wait_while_alive(&alive, &wake, seen, WAIT_SLICE);
            continue;
        }
        let live: HashSet<i64> = pending.iter().map(|row| row.chat).collect();
        last_sent.retain(|chat, _| live.contains(chat));
        ready_at.retain(|chat, _| live.contains(chat));
        backoff.retain(|chat, _| live.contains(chat));
        retain_delivered(&store, &mut delivered);

        let mut progressed = false;
        let mut hit_global_cap = false;
        let mut blocked: HashSet<i64> = HashSet::new();
        for item in pending {
            if alive.upgrade().is_none() {
                return;
            }
            if blocked.contains(&item.chat) {
                continue;
            }
            let now = Instant::now();
            if chat_waiting(item.chat, now, &last_sent, &ready_at) {
                blocked.insert(item.chat);
                continue;
            }
            prune_window(&mut sent_at, now);
            if sent_at.len() >= GLOBAL_PER_SECOND {
                hit_global_cap = true;
                break;
            }
            let retry_ack = delivered.contains_key(&item.id);
            match hold(&store, item.id, item.chat) {
                Held::Missing => {
                    delivered.remove(&item.id);
                }
                Held::Waiting => {}
                Held::Unpaired => {
                    log::warn!(
                        "telegram notification dropped for chat {}: not paired",
                        item.chat
                    );
                    if !ack_saved(
                        &store,
                        item.id,
                        item.chat,
                        &mut ready_at,
                        &mut backoff,
                        &mut delivered,
                        &mut stale,
                    ) {
                        blocked.insert(item.chat);
                    }
                    progressed = true;
                }
                Held::Revoked => {
                    log::warn!(
                        "telegram notification dropped for chat {}: core no longer visible",
                        item.chat
                    );
                    if !ack_saved(
                        &store,
                        item.id,
                        item.chat,
                        &mut ready_at,
                        &mut backoff,
                        &mut delivered,
                        &mut stale,
                    ) {
                        blocked.insert(item.chat);
                    }
                    progressed = true;
                }
                // Telegram already accepted this id. Retry the ack; do not send again.
                Held::Ready(..) if retry_ack => {
                    if !ack_saved(
                        &store,
                        item.id,
                        item.chat,
                        &mut ready_at,
                        &mut backoff,
                        &mut delivered,
                        &mut stale,
                    ) {
                        blocked.insert(item.chat);
                    }
                    progressed = true;
                }
                // A menu screen's picture outlived by a backoff or a restart would cover whatever
                // the chat shows now with an old state: it goes unsent.
                Held::Ready(row) if redraw_outlived(&row, crate::util::time::now_unix_secs()) => {
                    log::info!(
                        "telegram redraw dropped for chat {}: older than {}s",
                        item.chat,
                        REDRAW_TTL_SECS
                    );
                    if !ack_saved(
                        &store,
                        item.id,
                        item.chat,
                        &mut ready_at,
                        &mut backoff,
                        &mut delivered,
                        &mut stale,
                    ) {
                        blocked.insert(item.chat);
                    }
                    progressed = true;
                }
                Held::Ready(row) => match send(&mut api, item.chat, &row, &store_path) {
                    Ok(message) => {
                        let sent = Instant::now();
                        last_sent.insert(item.chat, sent);
                        sent_at.push_back(sent);
                        let accepted = Accepted {
                            auto: row
                                .auto
                                .as_ref()
                                .map(|auto| (auto.kind, message.message_id)),
                            card: row.card.map(|key| (key, message.message_id)),
                        };
                        delivered.insert(item.id, accepted);
                        backoff.remove(&item.chat);
                        ready_at.remove(&item.chat);
                        if !ack_saved(
                            &store,
                            item.id,
                            item.chat,
                            &mut ready_at,
                            &mut backoff,
                            &mut delivered,
                            &mut stale,
                        ) {
                            blocked.insert(item.chat);
                        }
                        progressed = true;
                    }
                    Err(error) if alive.upgrade().is_none() => {
                        log::warn!(
                            "telegram notification kept for chat {}: shutdown during send: {error}",
                            item.chat
                        );
                        return;
                    }
                    Err(error)
                        if is_unreachable_chat(&error) || is_permanent_bad_request(&error) =>
                    {
                        log::warn!(
                            "telegram notification dropped for chat {}: {error}",
                            item.chat
                        );
                        if !ack_saved(
                            &store,
                            item.id,
                            item.chat,
                            &mut ready_at,
                            &mut backoff,
                            &mut delivered,
                            &mut stale,
                        ) {
                            blocked.insert(item.chat);
                        }
                        progressed = true;
                    }
                    Err(error) => {
                        log::warn!(
                            "telegram notification deferred for chat {}: {error}",
                            item.chat
                        );
                        let wait = failure_delay(&mut backoff, item.chat, &error);
                        ready_at.insert(item.chat, Instant::now() + wait);
                        blocked.insert(item.chat);
                    }
                },
            }
        }
        tidy_replaced(&mut api, &mut stale);
        if !progressed || hit_global_cap {
            wait_while_alive(&alive, &wake, seen, WAIT_SLICE);
        }
    }
}

/// Forget accepted ids no longer queued, preserving ack retries for ids still present.
fn retain_delivered(store: &Mutex<NotifyStore>, delivered: &mut HashMap<u64, Accepted>) {
    let guard = lock_store(store);
    delivered.retain(|id, _| guard.file.outbox.by_id(*id).is_some());
}

/// Copy only each chat's first row in file order, independently of the remaining queue length.
/// The lock is not held across the network call; pacing and grants are checked again by `hold`.
fn snapshot(store: &Mutex<NotifyStore>) -> Vec<Pending> {
    lock_store(store)
        .file
        .outbox
        .heads()
        .into_iter()
        .cloned()
        .collect()
}

/// Re-read one row so a concurrent ack is not sent again.
///
/// A missing allow map waits. A chat absent from the published map is unpaired.
/// An owner grant (`None`) may see any disclosure. A viewer grant must contain
/// every disclosed core; an unknown row (`cores: None`) is revoked for a viewer.
/// `Some([])` is allowed for every viewer.
fn hold(store: &Mutex<NotifyStore>, id: u64, chat: i64) -> Held {
    let guard = lock_store(store);
    let Some(row) = guard.file.outbox.by_id(id) else {
        return Held::Missing;
    };
    let Some(allowed) = guard.allowed.as_ref() else {
        return Held::Waiting;
    };
    let Some(grant) = allowed.get(&chat) else {
        return Held::Unpaired;
    };
    if grant_allows(&row.cores, grant) {
        Held::Ready(Box::new(row.clone()))
    } else {
        Held::Revoked
    }
}

/// Whether `grant` permits a row that discloses `cores`.
///
/// Args:
///     cores: Disclosure on the row.
///     grant: `None` is the owner. `Some` is the viewer's visible cores.
///
/// Returns:
///     `true` when the sender may deliver the row.
fn grant_allows(cores: &Option<Vec<u64>>, grant: &Option<BTreeSet<u64>>) -> bool {
    match grant {
        None => true,
        Some(visible) => cores_kept(cores, visible, false),
    }
}

/// Save the removal and forget `id` when that save lands.
///
/// A failed save leaves the id in `delivered` and backs the chat off, so a body Telegram already
/// accepted is not sent again on the next pass. The wait comes from [`bump_backoff`].
///
/// Args:
///     store: Shared outbox.
///     id: Row to remove.
///     chat: Chat that owns the row. A failed save backs this chat off.
///     ready_at: Per-chat instant before which the sender skips the chat.
///     backoff: Per-chat extra wait. A failed save stores the next doubled wait here.
///     delivered: Ids Telegram has accepted in this process and not yet acked, with the
///         automatic report each one is.
///     stale: Receives `(chat, message)` of an automatic report the acked one replaced.
///
/// Returns:
///     Whether the row is gone from the store.
fn ack_saved(
    store: &Mutex<NotifyStore>,
    id: u64,
    chat: i64,
    ready_at: &mut HashMap<i64, Instant>,
    backoff: &mut HashMap<i64, Duration>,
    delivered: &mut HashMap<u64, Accepted>,
    stale: &mut Vec<(i64, i64)>,
) -> bool {
    let accepted = delivered.get(&id).copied().unwrap_or_default();
    let Some(previous) = finish_ack(store, id, chat, accepted, ready_at, backoff) else {
        return false;
    };
    delivered.remove(&id);
    stale.extend(previous.map(|message| (chat, message)));
    true
}

/// Save the removal. On failure, back the chat off so a full disk does not spin the thread.
///
/// Args:
///     store: Shared outbox.
///     id: Row to remove.
///     chat: Chat that owns the row.
///     accepted: What Telegram accepted for the row, when it is a report or a waiting card.
///     ready_at: Per-chat instant before which the sender skips the chat.
///     backoff: Per-chat extra wait advanced by [`bump_backoff`] when the save fails.
///
/// Returns:
///     `Some` when the row is gone from the store, carrying the message the report replaced.
fn finish_ack(
    store: &Mutex<NotifyStore>,
    id: u64,
    chat: i64,
    accepted: Accepted,
    ready_at: &mut HashMap<i64, Instant>,
    backoff: &mut HashMap<i64, Duration>,
) -> Option<Option<i64>> {
    match durable_ack(store, id, chat, accepted.auto, accepted.card) {
        Ok(previous) => Some(previous),
        Err(error) => {
            log::warn!("telegram notification ack failed for id {id}: {error}");
            let wait = bump_backoff(backoff, chat);
            ready_at.insert(chat, Instant::now() + wait);
            None
        }
    }
}

/// Send one row: a deal chart as a photo with its caption (the caption alone when its file is
/// gone), an automatic report as a rich message with its buttons, a redraw as an edit of its
/// message with its buttons, an edit as an edit of its message, anything else as HTML.
fn send(
    api: &mut BotApi,
    chat: i64,
    row: &Pending,
    store_path: &Path,
) -> Result<crate::telegram::api::Message, crate::telegram::api::ApiError> {
    if let Some(png) = photo::read_photo(store_path, row) {
        return photo::send_chart(api, chat, png, &row.html);
    }
    match (&row.auto, row.edit) {
        (Some(auto), _) => api.rich_message(chat, None, &row.html, &auto.keyboard),
        (None, Some(message)) => match &row.redraw {
            Some(keyboard) => api.rich_message(chat, Some(message), &row.html, keyboard),
            None => api.edit_html(chat, message, &row.html),
        },
        (None, None) => api.send_html(chat, &row.html),
    }
}

/// Delete the messages automatic reports replaced. One attempt each: a message that cannot be
/// deleted stays in the chat, which is not an error.
fn tidy_replaced(api: &mut BotApi, stale: &mut Vec<(i64, i64)>) {
    for (chat, message) in stale.drain(..) {
        if let Err(error) = api.tidy_message(chat, message) {
            log::debug!("telegram auto report {message} in chat {chat} not deleted: {error}");
        }
    }
}

/// Whether this chat must wait for its gap or its failure backoff.
///
/// Args:
///     chat: Destination chat id. A negative id uses the group gap.
///     now: Instant of this pass.
///     last_sent: Instant of the previous successful send, per chat.
///     ready_at: Instant before which a failure backoff still holds, per chat.
///
/// Returns:
///     `true` when the chat must be skipped on this pass.
fn chat_waiting(
    chat: i64,
    now: Instant,
    last_sent: &HashMap<i64, Instant>,
    ready_at: &HashMap<i64, Instant>,
) -> bool {
    ready_at.get(&chat).is_some_and(|at| now < *at)
        || last_sent
            .get(&chat)
            .is_some_and(|at| now.saturating_duration_since(*at) < chat_gap(chat))
}

/// Network backoff and Telegram's explicit flood deadline already apply to the sender.
fn failure_delay(backoff: &mut HashMap<i64, Duration>, chat: i64, error: &ApiError) -> Duration {
    match error {
        ApiError::Timeout | ApiError::Transport | ApiError::Protocol => CHAT_BACKOFF_START,
        ApiError::Telegram {
            retry_after_secs: Some(_),
            ..
        } => Duration::ZERO,
        _ => bump_backoff(backoff, chat),
    }
}

/// Next extra wait for `chat`, then store the doubled wait capped at [`CHAT_BACKOFF_CAP`].
///
/// The first failure returns [`CHAT_BACKOFF_START`]. A later failure returns the value the
/// previous call stored. A successful send removes the entry, so the next failure starts at
/// five seconds again.
///
/// Args:
///     backoff: Per-chat wait that the next failure will return.
///     chat: Chat that just failed.
///
/// Returns:
///     How long this chat should wait before the next attempt.
fn bump_backoff(backoff: &mut HashMap<i64, Duration>, chat: i64) -> Duration {
    let current = backoff.get(&chat).copied().unwrap_or(CHAT_BACKOFF_START);
    let doubled = current.saturating_mul(2).min(CHAT_BACKOFF_CAP);
    backoff.insert(chat, doubled);
    current
}

/// Minimum gap before the next successful send to `chat`.
///
/// Args:
///     chat: Destination chat id.
///
/// Returns:
///     Three seconds for a negative id (a group or channel), otherwise one second.
fn chat_gap(chat: i64) -> Duration {
    if chat < 0 {
        CHAT_GAP_GROUP
    } else {
        CHAT_GAP_PRIVATE
    }
}

/// Drop send timestamps that have left the rolling window.
fn prune_window(sent_at: &mut VecDeque<Instant>, now: Instant) {
    while sent_at
        .front()
        .is_some_and(|at| now.saturating_duration_since(*at) >= GLOBAL_WINDOW)
    {
        sent_at.pop_front();
    }
}

/// Wait up to `total` for an outbox change past `seen`, returning at once when the service owner
/// is already gone. Stopping the service bumps `wake`, so shutdown never waits out the slice.
/// Never called with the store lock held.
fn wait_while_alive(alive: &Weak<()>, wake: &NotifyWake, seen: u64, total: Duration) {
    if alive.upgrade().is_none() {
        return;
    }
    wake.wait_past(seen, total);
}

/// Recover a poisoned outbox lock. The sender must keep draining after a caller panicked.
pub(super) fn lock_store(store: &Mutex<NotifyStore>) -> std::sync::MutexGuard<'_, NotifyStore> {
    store
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
