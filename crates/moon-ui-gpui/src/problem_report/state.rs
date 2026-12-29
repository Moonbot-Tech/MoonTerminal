//! One editable report per process. Only the active draft can publish a saved revision.

use super::model::*;
use moon_core::problem_report::store::SaveError;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) use moon_core::problem_report::compose::WORDS as MAX_WORDS;

/// The primary action remains available while collection runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Stage {
    Collect,
    Ready,
    Wait,
}

/// A clipboard receipt outlives edits until another application takes ownership.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Outcome {
    Editing,
    Copied,
    Shown,
    Busy,
    Refused,
    Incomplete,
    Full,
    Failed,
    NoFolder,
}

/// Only one of these surfaces can obscure the editor.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub(super) enum Layer {
    #[default]
    Editor,
    Names,
    Preview,
    Picture(Shot),
    PreviewPicture(Shot),
}

/// A saved revision queued for platform I/O. Cancellation also covers a stalled executor.
pub(super) struct Delivery {
    pub number: u64,
    pub paths: Vec<PathBuf>,
    pub valid: Arc<AtomicBool>,
}

/// Facts captured together stay together through swaps.
pub(super) struct Draft {
    pub at: i64,
    pub source: Option<Press>,
    pub local_fault: Option<super::window::front::LocalFault>,
    pub automatic: bool,
    pub frozen: bool,
    pub work: Work,
    pub cores: Vec<CoreName>,
    pub offers: Vec<Offer>,
    pub offered: bool,
    pub included: Vec<Shot>,
    pub current: Option<Shot>,
    pub dropped: Option<Shot>,
    pub preview: Option<Preview>,
    pub revision: Revision,
    pub outcome: Outcome,
    pub folder_failed: bool,
    pub saved: Option<(u64, PathBuf)>,
    pub stage: Stage,
    saving: bool,
    delivery: Option<Arc<AtomicBool>>,
    words: String,
    deferred_words: Option<String>,
    retaking: bool,
    pub failed: bool,
}

impl Draft {
    /// Revision zero belongs to the initial capture.
    pub fn new(
        at: i64,
        local_fault: Option<super::window::front::LocalFault>,
        automatic: bool,
        work: Work,
    ) -> Self {
        Self {
            at,
            source: None,
            local_fault,
            automatic,
            frozen: false,
            work,
            cores: vec![],
            offers: vec![],
            offered: false,
            included: vec![],
            current: None,
            dropped: None,
            preview: None,
            revision: 0,
            outcome: Outcome::Editing,
            folder_failed: false,
            saved: None,
            stage: Stage::Collect,
            saving: false,
            delivery: None,
            words: String::new(),
            deferred_words: None,
            retaking: false,
            failed: false,
        }
    }

    /// Keep a typed word through a delayed capture without invalidating the only Offers update.
    fn edit(&mut self, words: &str) {
        if self.failed {
            return;
        }
        self.cancel();
        if !self.offered || self.retaking {
            self.preview = None;
            self.deferred_words = Some(words.to_owned());
            return;
        }
        self.words = words.to_owned();
        self.advance();
        self.send(Command::Words(self.revision, self.words.clone()));
    }

    /// Disconnecting a worker must never strand a pending action.
    fn send(&mut self, command: Command) {
        if self.work.commands.send(command).is_err() {
            self.fail();
        }
    }

    /// Make a stopped collection visible even when the channel closed without a final update.
    pub fn fail(&mut self) {
        self.cancel();
        self.failed = true;
        self.outcome = Outcome::Failed;
        self.stage = Stage::Ready;
    }

    /// Cancel automatic publication without forgetting a valid preview.
    fn cancel(&mut self) {
        if let Some(flag) = self.delivery.take() {
            flag.store(false, Ordering::Release);
        }
        self.saving = false;
        if self.stage == Stage::Wait {
            self.stage = if self.ready() {
                Stage::Ready
            } else {
                Stage::Collect
            };
        }
        self.outcome = Outcome::Editing;
    }

    /// A mutation never leaves a preview of the preceding revision on screen.
    fn advance(&mut self) {
        self.cancel();
        self.revision += 1;
        self.preview = None;
        self.saved = None;
        self.folder_failed = false;
        for offer in &mut self.offers {
            if offer.picture.is_ok() {
                offer.picture = Ok(None);
            }
        }
        self.stage = Stage::Collect;
    }

    /// Change the ordered attachment list once, independently of selection-only clicks.
    fn include(&mut self) {
        self.advance();
        self.send(Command::Include(self.revision, self.included.clone()));
    }

    /// An already included picture can be inspected without invalidating a successful copy.
    pub fn select(&mut self, shot: Shot) {
        if self.retaking
            || !self
                .offers
                .iter()
                .any(|o| o.shot == shot && o.picture.is_ok())
        {
            return;
        }
        self.current = Some(shot);
        self.dropped = None;
        if !self.included.contains(&shot) {
            self.included.push(shot);
            self.include();
        }
    }

    /// Keep the last removed image available for undo, including with a single offer.
    pub fn remove(&mut self) {
        if self.retaking {
            return;
        }
        if let Some(shot) = self.current.take() {
            self.included.retain(|s| *s != shot);
            self.current = self.included.first().copied();
            self.dropped = self.current.is_none().then_some(shot);
            self.include();
        }
    }

    /// Keep the original incident while refreshing the offered windows.
    pub fn retake(&mut self) {
        if !self.offered || self.retaking {
            return;
        }
        self.advance();
        self.retaking = true;
        self.send(Command::Retake(self.revision, self.current));
    }

    /// Wait for both halves of the draft, regardless of arrival order.
    pub(super) fn ready(&self) -> bool {
        self.offered
            && !self.retaking
            && self.deferred_words.is_none()
            && self.included.iter().all(|shot| {
                self.offers
                    .iter()
                    .any(|o| o.shot == *shot && matches!(o.picture, Ok(Some(_))))
            })
            && self.preview.as_ref().is_some_and(|p| p.pending.is_empty())
    }

    /// Latch exactly one request. A second press cannot queue another copy.
    pub fn request(&mut self) {
        if self.stage == Stage::Wait {
            return;
        }
        if self.failed {
            self.fail();
            return;
        }
        self.outcome = Outcome::Editing;
        self.stage = Stage::Wait;
        self.progress();
    }

    /// Save only a complete preview. A close while collecting leaves no pending command.
    fn progress(&mut self) {
        if !self.ready() {
            return;
        }
        if self.stage != Stage::Wait {
            self.stage = Stage::Ready;
        } else if !self.saving {
            self.saving = true;
            self.send(Command::Save(self.revision));
        }
    }

    /// Accept only the current work channel and revision. Never publish a partial file list.
    pub fn update(&mut self, update: Update) -> Option<Delivery> {
        match update {
            Update::Cores(cores) => self.cores = cores,
            Update::Offers(r, offers, included) if r == self.revision => {
                self.offers = offers;
                self.offered = true;
                self.included = included;
                self.current = self
                    .current
                    .filter(|s| self.included.contains(s))
                    .or_else(|| self.included.first().copied());
                self.dropped = None;
                self.retaking = false;
                if let Some(words) = self.deferred_words.take() {
                    let waiting = self.stage == Stage::Wait;
                    self.edit(&words);
                    if waiting {
                        self.request();
                    }
                }
            }
            Update::Pictures(r, pictures)
                if r == self.revision && self.deferred_words.is_none() && !self.retaking =>
            {
                // This revision's complete image list is authoritative even when an older
                // Offers carrying a caption failure was skipped during a keystroke.
                for offer in &mut self.offers {
                    if self.included.contains(&offer.shot)
                        && !pictures.iter().any(|(id, _)| *id == offer.shot)
                    {
                        offer.picture = Err(NoPicture::NotReadable);
                    }
                }
                self.included
                    .retain(|id| pictures.iter().any(|(shot, _)| shot == id));
                self.current = self
                    .current
                    .filter(|id| self.included.contains(id))
                    .or_else(|| self.included.first().copied());
                for (shot, pic) in pictures {
                    if self.included.contains(&shot)
                        && let Some(item) = self.offers.iter_mut().find(|o| o.shot == shot)
                    {
                        item.picture = Ok(Some(pic));
                    }
                }
            }
            Update::Preview(r, preview) if r == self.revision && self.deferred_words.is_none() => {
                if self.saved.is_some()
                    && self
                        .preview
                        .as_ref()
                        .is_some_and(|p| p.text != preview.text)
                {
                    self.saved = None;
                    self.outcome = Outcome::Editing;
                }
                self.preview = Some(preview)
            }
            Update::Saved(r, saved, paths)
                if r == self.revision && self.saving && self.delivery.is_none() =>
            {
                if saved.pictures.len() != self.included.len()
                    || !paths.iter().eq(saved.pictures.iter().chain([&saved.text]))
                {
                    self.finish(Outcome::Incomplete);
                    return None;
                }
                self.folder_failed = false;
                self.saved = Some((saved.number, saved.text));
                let valid = Arc::new(AtomicBool::new(true));
                self.delivery = Some(valid.clone());
                return Some(Delivery {
                    number: saved.number,
                    paths,
                    valid,
                });
            }
            Update::SaveFailed(r, error) if r == self.revision && self.saving => {
                self.finish(match error {
                    SaveError::Full => Outcome::Full,
                    SaveError::Other => Outcome::Failed,
                });
            }
            Update::Failed => self.fail(),
            _ => return None,
        }
        self.progress();
        None
    }

    /// A disconnected producer cannot deliver any more updates or satisfy a pending copy.
    pub fn receive(&mut self) -> Option<Update> {
        if self.failed {
            return None;
        }
        match self.work.updates.try_recv() {
            Ok(u) => Some(u),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Update::Failed),
        }
    }

    /// Only the owner of the in-flight delivery may change the footer.
    pub fn delivered(&mut self, valid: &Arc<AtomicBool>, outcome: Outcome) {
        if self
            .delivery
            .as_ref()
            .is_some_and(|flag| Arc::ptr_eq(flag, valid))
        {
            self.finish(outcome);
        }
    }

    /// Keep saved paths for folder recovery when clipboard publication failed.
    fn finish(&mut self, outcome: Outcome) {
        self.cancel();
        self.outcome = outcome;
        self.stage = Stage::Ready;
    }

    /// Folder launch is independent of pasteboard ownership and can finish after a new edit.
    pub fn revealed(&mut self, number: u64, ok: bool) {
        if self.saved.as_ref().is_some_and(|(n, _)| *n == number) {
            self.folder_failed = !ok;
            if ok && self.outcome == Outcome::NoFolder {
                self.outcome = Outcome::Shown;
            }
        }
    }

    /// Retire an outstanding disk request so it cannot satisfy a later press after reopening.
    fn suspend(&mut self) {
        if self.saving {
            self.include();
        } else if self.outcome != Outcome::Shown {
            self.cancel();
        }
    }

    /// Restore the main action if another application replaced the file list.
    pub fn lost(&mut self) {
        if self.outcome == Outcome::Copied {
            self.cancel();
        }
        let _ = self.work.commands.send(Command::Pinned(None));
    }

    /// Notify the collector which saved directory must survive pruning.
    pub fn pin(&self, number: Option<u64>) {
        let _ = self.work.commands.send(Command::Pinned(number));
    }
}

/// Words belong to the editor, not to the object it currently describes.
pub(super) struct State {
    pub draft: Draft,
    pub previous: Option<Draft>,
    pub words: String,
    pub layer: Layer,
}

impl State {
    /// Start with an empty message.
    pub fn new(draft: Draft) -> Self {
        Self {
            draft,
            previous: None,
            words: String::new(),
            layer: Layer::Editor,
        }
    }

    /// Reject overlong input as a unit so the visible and submitted text always match.
    pub fn edit(&mut self, words: &str) {
        if words.chars().count() <= MAX_WORDS && self.words != words {
            self.words = words.to_owned();
            self.draft.edit(words);
        }
    }

    /// Preserve the user's words but never a pending save or a completed copy.
    pub fn replace(&mut self, mut draft: Draft) {
        self.layer = Layer::Editor;
        self.draft.suspend();
        draft.cancel();
        if draft.words != self.words || draft.deferred_words.is_some() {
            draft.edit(&self.words);
        }
        if draft.offered && !self.words.is_empty() {
            draft.send(Command::Recheck);
        }
        let old = std::mem::replace(&mut self.draft, draft);
        if !old.failed {
            self.previous = Some(old);
        }
    }

    /// Restore an incident without repeating its capture.
    pub fn swap(&mut self) {
        if let Some(previous) = self.previous.take() {
            self.replace(previous);
        }
    }

    /// Revalidate retained text against settings changed while the window was closed.
    pub fn resume_words(&mut self) {
        if !self.words.is_empty() {
            self.draft.send(Command::Recheck);
        }
    }

    /// Escape dismisses one layer, then the window.
    pub fn escape(&mut self) -> bool {
        match std::mem::take(&mut self.layer) {
            Layer::Editor => true,
            Layer::PreviewPicture(_) => {
                self.layer = Layer::Preview;
                false
            }
            _ => false,
        }
    }

    /// A closed, uncopied report retains its channel, including any queued updates.
    pub fn close(&mut self) -> bool {
        self.layer = Layer::Editor;
        let keep = self.draft.outcome != Outcome::Copied;
        self.draft.suspend();
        keep
    }
}

#[cfg(test)]
mod tests;
