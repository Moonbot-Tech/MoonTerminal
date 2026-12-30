//! The boundary between the report window and the work behind it.
//!
//! The window sends commands and draws updates. It never reads the terminal's state, a log or a
//! file by itself. Each draft owns a channel. Revisions identify stale edits, pictures,
//! previews and save results within that channel.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Mutex, mpsc,
        mpsc::{Receiver, Sender},
    },
    time::Instant,
};

use gpui::{AnyWindowHandle, RenderImage};
use moon_core::problem_report::{
    compose::Section,
    input::Origin,
    logs::{CoverageState, Source},
    store::{SaveError, Saved},
};

/// One press of an entry. The facts of the object are copied before any menu or row can change.
#[derive(Clone)]
pub struct Press {
    /// UTC milliseconds, shared by the title, the pictures and the file.
    pub at: i64,
    /// The same moment on the monotonic clock, for the picture's time budget.
    pub pressed: Instant,
    pub origin: Origin,
    /// The core and coin of the object. None in an overview: never the picked core instead.
    pub core: Option<u64>,
    pub coin: Option<String>,
    /// The entry's host, or the preceding active window for a status bar press if known.
    pub from: Option<AnyWindowHandle>,
}

/// A text edit, a picture choice or a retake starts a new revision.
pub type Revision = u64;

/// A window of the terminal within one report.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Shot(pub u64);

/// Requests of the report window. Sending never blocks.
pub enum Command {
    /// Latest words, sent on every edit. The receiver waits for a pause in typing.
    Words(Revision, String),
    /// Included windows in the order of their files.
    Include(Revision, Vec<Shot>),
    /// Refresh the requested shot and discover new windows without changing the original facts or logs.
    /// Without a target, prefer the source window if readable, then the first readable one.
    Retake(Revision, Option<Shot>),
    /// Refresh private vocabulary for a resumed or swapped draft without changing its words.
    Recheck,
    /// Write this revision to disk, as soon as it is complete.
    Save(Revision),
    /// Files of this saved report are on the clipboard, or None when another owner took it.
    Pinned(Option<u64>),
}

/// Why a window has no picture. The window owns the wording.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NoPicture {
    /// The platform cannot photograph its own window.
    Unsupported,
    /// macOS before 14.4.
    OldSystem,
    /// Device pixels cannot carry a verifiable stamp at this zoom.
    SmallScale,
    /// The window or the full set ran out of acquisition time.
    #[cfg(any(windows, target_os = "macos", test))]
    OutOfTime,
    /// The compositor only returned unmarked or earlier frames.
    #[cfg(any(windows, target_os = "macos", test))]
    Stale,
    /// Hidden, minimised or otherwise unavailable.
    NotReadable,
    /// An open menu, list, dialog or notification could not be covered.
    OpenLayer,
    /// This surface has no proven cover.
    Unproven,
}

/// An offered window. The title is for the trader's own screen and never enters the file.
#[derive(Clone)]
pub struct Offer {
    pub shot: Shot,
    pub title: String,
    /// Why the last attempt left the previous covered picture in place.
    pub retake: Option<NoPicture>,
    /// Ok(None) has a covered body and is rendered when included.
    pub picture: Result<Option<Picture>, NoPicture>,
}

/// The finished picture, plates and caption strip included: exactly the PNG that will be saved.
#[derive(Clone)]
pub struct Picture {
    pub taken_at: i64,
    pub shown: Arc<RenderImage>,
    pub png: Arc<[u8]>,
}

/// Distinguish an intentional size cut from lost evidence before dropping the records.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LogIssue {
    Limited,
    Warning(CoverageState),
}

/// The exact text of the file for one revision, or what is ready of it.
#[derive(Clone)]
pub struct Preview {
    /// Saved text basename and progress through the requested core logs only.
    pub file_name: Arc<str>,
    pub cores_total: usize,
    pub cores_done: usize,
    pub text: Arc<str>,
    pub sections: Arc<[Section]>,
    /// Sources still being collected, in report order. Empty means complete.
    pub pending: Vec<Source>,
    /// Sources that are not whole, with the reason the window names.
    pub incomplete: Vec<(Source, LogIssue)>,
}

/// A core number of the report beside its real name, for the trader's own screen only.
#[derive(Clone)]
pub struct CoreName {
    pub uid: u64,
    pub name: String,
    pub exchange: String,
}

/// Answers of the background work, in any order.
pub enum Update {
    /// The editor can open while the worker collects the remaining clients.
    Captured,
    /// Core numbers, once per press.
    Cores(Vec<CoreName>),
    /// Inventory and authoritative selection at opening, on retake and after losing an attachment.
    Offers(Revision, Vec<Offer>, Vec<Shot>),
    /// All included pictures accompany every published preview of this revision.
    Pictures(Revision, Vec<(Shot, Picture)>),
    Preview(Revision, Preview),
    /// Paths in the order the clipboard receives them: the pictures, then the text.
    Saved(Revision, Saved, Vec<PathBuf>),
    SaveFailed(Revision, SaveError),
    /// The work ended without a report. The words stay in the window.
    Failed,
}

/// One draft's two ends. Dropping it ends the background work.
pub struct Work {
    pub commands: Sender<Command>,
    pub updates: Updates,
}

/// One wake per outstanding event. Replacing a preview reuses its unconsumed wake.
type Queue = Arc<Mutex<VecDeque<Update>>>;

/// Receipts and offers are durable. Only the newest unpublished picture/text pair is needed.
#[derive(Clone)]
pub(super) struct Publisher {
    queue: Queue,
    wake: Sender<()>,
}

/// The UI takes one event at a time without ever waiting on the worker's composition.
pub struct Updates {
    queue: Queue,
    wake: Receiver<()>,
}

/// A separate mailbox for each draft, including a suspended incident.
pub(super) fn updates() -> (Publisher, Updates) {
    let (wake, recv) = mpsc::channel();
    let queue = Queue::default();
    (
        Publisher {
            queue: queue.clone(),
            wake,
        },
        Updates { queue, wake: recv },
    )
}

impl Publisher {
    /// Keep all non-replaceable events in producer order.
    pub(super) fn send(&self, event: Update) -> Result<(), ()> {
        self.queue.lock().map_err(|_| ())?.push_back(event);
        self.wake.send(()).map_err(|_| ())
    }

    /// Replace both halves under one lock, even if the UI has already consumed the first half.
    pub(super) fn publish(
        &self,
        rev: Revision,
        images: Vec<(Shot, Picture)>,
        preview: Preview,
    ) -> Option<()> {
        let mut queue = self.queue.lock().ok()?;
        let before = queue.len();
        queue.retain(|event| !matches!(event, Update::Pictures(..) | Update::Preview(..)));
        queue.push_back(Update::Pictures(rev, images));
        queue.push_back(Update::Preview(rev, preview));
        for _ in before..queue.len() {
            self.wake.send(()).ok()?;
        }
        Some(())
    }
}

impl Updates {
    /// Disconnection has the same meaning as a worker failure to the window.
    pub fn try_recv(&self) -> Result<Update, mpsc::TryRecvError> {
        self.wake.try_recv()?;
        self.queue
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
            .ok_or(mpsc::TryRecvError::Disconnected)
    }

    /// A blocking receiver is only needed by the synthetic worker clients.
    #[cfg(test)]
    pub fn recv_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<Update, mpsc::RecvTimeoutError> {
        self.wake.recv_timeout(timeout)?;
        self.queue
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
            .ok_or(mpsc::RecvTimeoutError::Disconnected)
    }
}
