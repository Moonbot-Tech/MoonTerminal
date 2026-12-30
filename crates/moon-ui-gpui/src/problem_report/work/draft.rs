//! Revision ownership, typing pause and save ordering.
use super::super::model::LogIssue;
use super::{shots::ShotBody, *};
#[cfg(test)]
pub(super) mod tests;
use moon_core::problem_report::{
    clean::Cleaner,
    compose::{self, CleanWords},
    logs::{CoverageState, LogBlock},
    store,
};
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    time::{Duration, Instant},
};

/// Editable state is independent of collection so edits can invalidate an outstanding save.
#[derive(Default)]
struct Edits {
    rev: Revision,
    words: String,
    quiet: Option<Instant>,
    include: Vec<Shot>,
    retake: Option<Option<Shot>>,
    save: bool,
    pinned: Option<u64>,
    dirty: bool,
    repaint: bool,
    check_words: bool,
    retaken: bool,
}

impl Edits {
    /// Every edit cancels a prior save even if collection has not returned yet.
    fn apply(&mut self, cmd: Command) {
        let rev = match &cmd {
            Command::Words(r, _)
            | Command::Include(r, _)
            | Command::Retake(r, _)
            | Command::Save(r) => *r,
            Command::Pinned(_) | Command::Recheck => self.rev,
        };
        if rev < self.rev {
            return;
        }
        match cmd {
            Command::Words(_, words) => {
                self.words = words;
                self.check_words = true;
                self.quiet = Some(Instant::now() + Duration::from_millis(150));
                self.repaint = true;
            }
            Command::Retake(_, target) => {
                self.retake = Some(target);
                self.check_words = true;
            }
            Command::Include(_, ids) => self.include = ids,
            Command::Save(_) => {
                if rev == self.rev {
                    self.save = true;
                    self.check_words = true;
                }
                return;
            }
            Command::Recheck => {
                self.check_words = true;
                return;
            }
            Command::Pinned(number) => {
                self.pinned = number;
                let _ = store::prune(number);
                return;
            }
        }
        self.rev = rev;
        self.dirty = true;
        self.save = false;
    }
}

/// Only complete previews may enter the save cache. The press and current editor share one cleaner.
pub(super) struct Draft<'a> {
    pub current: Option<&'a dyn Fn() -> Option<Option<KnownValues>>>,
    recv: Receiver<Command>,
    pub send: Publisher,
    cores_total: usize,
    edits: Edits,
    shots: Vec<ShotBody>,
    snapshot: Option<Snapshot>,
    logs: Vec<LogBlock>,
    // The collector can return its old prefix again after a mid-collection refresh.
    refreshed: bool,
    preview: Option<Preview>,
    clean: Option<CleanWords>,
}

impl Draft<'_> {
    /// The first offered window is the only default selection.
    pub fn new(recv: Receiver<Command>, send: Publisher, shots: Vec<ShotBody>) -> Self {
        let include = shots
            .first()
            .filter(|s| s.body.is_some())
            .map(|s| s.offer.shot)
            .into_iter()
            .collect();
        Self {
            current: None,
            cores_total: 0,
            recv,
            send,
            edits: Edits {
                dirty: true,
                include,
                ..Default::default()
            },
            shots,
            snapshot: None,
            logs: Vec::new(),
            refreshed: false,
            preview: None,
            clean: None,
        }
    }

    /// The initial strip contains only public metadata and needs no vocabulary build.
    pub fn initial_offers(&mut self) -> Option<()> {
        self.paint();
        self.edits.retaken = false;
        self.offers()
    }

    /// Publish the choices and selection. The first update can end the editor's opening wait early.
    fn offers(&self) -> Option<()> {
        self.send
            .send(Update::Offers(
                self.edits.rev,
                shots::offers(&self.shots),
                self.edits.include.clone(),
            ))
            .ok()
    }

    /// Accept commands that arrived during a blocking step, before publishing its result.
    pub(super) fn drain(&mut self) -> Option<()> {
        loop {
            match self.recv.try_recv() {
                Ok(command) => self.edits.apply(command),
                Err(TryRecvError::Empty) => {
                    let before = self.edits.include.len();
                    self.edits.include.retain(|id| {
                        self.shots
                            .iter()
                            .any(|shot| shot.offer.shot == *id && shot.body.is_some())
                    });
                    if self.edits.include.len() != before {
                        self.edits.retaken = true;
                        self.edits.dirty = true;
                    }
                    return Some(());
                }
                Err(TryRecvError::Disconnected) => return None,
            }
        }
    }

    /// Keep a single set of cleaned records for all later revisions.
    pub fn collect(
        &mut self,
        snapshot: Snapshot,
        cleaner: &mut Cleaner,
        capture: &mut Camera<'_>,
    ) -> Option<()> {
        self.drain()?;
        self.snapshot = Some(snapshot);
        self.charts(true)?;
        let snap = self.snapshot.as_mut()?;
        let i = &mut snap.input;
        let budget = compose::budget_with_display(i, cleaner, &snap.display);
        // Keep the time interval for partial previews. Move the potentially large
        // ring buffers into the read instead of copying them for each edit.
        let request = logs::LogRequest {
            cores: std::mem::take(&mut i.logs.cores),
            peers: std::mem::take(&mut i.logs.peers),
            ..i.logs
        };
        self.cores_total = request.cores.len();
        let sources: Vec<_> = request
            .terminal
            .then_some(Source::Terminal)
            .into_iter()
            .chain(request.cores.iter().map(|s| Source::Core(s.uid)))
            .collect();
        self.progress(cleaner, &sources, capture)?;
        let cleaner = std::cell::RefCell::new(cleaner);
        let mut alive = Some(());
        let collected = attempt(|| {
            logs::collect(
                &request,
                budget,
                |source, line| compose::clean_record(*cleaner.borrow_mut(), source, line),
                |done, total, partial| {
                    if alive.is_some() && done < total {
                        alive = self.prefix(*cleaner.borrow_mut(), &sources, partial, capture);
                    }
                },
            )
        });
        alive?;
        self.snapshot.as_mut()?.input.logs = request;
        let blocks = collected
            .and_then(Result::ok)
            .unwrap_or_else(|| unavailable(&sources));
        self.accept_logs(blocks, *cleaner.borrow_mut());
        self.drain()
    }

    /// Recheck returning prefixes as well as the final collection, including rows
    /// that the collector cleaned before the latest vocabulary change.
    fn accept_logs(&mut self, blocks: Vec<LogBlock>, cleaner: &mut Cleaner) {
        self.logs = blocks;
        self.edits.dirty = true;
        if self.refreshed {
            self.clean_logs(cleaner);
        }
    }

    /// Reinspect each cached row and let the collector account for individual refusals.
    fn clean_logs(&mut self, cleaner: &mut Cleaner) {
        for block in &mut self.logs {
            block.recheck(cleaner);
        }
    }

    /// A source leaves pending only when its cleaned records have entered this composition.
    fn prefix(
        &mut self,
        cleaner: &mut Cleaner,
        sources: &[Source],
        partial: Option<Vec<LogBlock>>,
        capture: &mut Camera<'_>,
    ) -> Option<()> {
        if let Some(blocks) = partial {
            self.accept_logs(blocks, cleaner);
        }
        self.progress(cleaner, &sources[self.logs.len()..], capture)
    }

    /// Check for edits at every source boundary, without publishing an older edit under a new number.
    fn progress(
        &mut self,
        cleaner: &mut Cleaner,
        pending: &[Source],
        capture: &mut Camera<'_>,
    ) -> Option<()> {
        self.drain()?;
        self.refresh(capture)?;
        if !self.edits.dirty
            || pending.is_empty()
            || self.edits.retake.is_some()
            || self.edits.quiet.is_some_and(|until| until > Instant::now())
        {
            return Some(());
        }
        self.compose(cleaner, pending)
    }

    /// Service the camera even when another log source is still pending.
    fn refresh(&mut self, capture: &mut Camera<'_>) -> Option<()> {
        if let Some(requested) = self.edits.retake.take() {
            let (target, new) = capture(&self.shots, requested)?;
            self.merge(target, new);
            self.drain()?;
        }
        Some(())
    }

    /// Wait without polling while idle. The timer only exists during typing.
    pub fn run(
        &mut self,
        cleaner: &mut Cleaner,
        mut capture: impl FnMut(&[ShotBody], Option<Shot>) -> Option<(Option<Shot>, Vec<ShotBody>)>,
    ) -> Option<()> {
        loop {
            self.drain()?;
            self.refresh(&mut capture)?;
            if self.edits.retake.is_some() {
                continue;
            }
            if let Some(until) = self.edits.quiet.take() {
                match self
                    .recv
                    .recv_timeout(until.saturating_duration_since(Instant::now()))
                {
                    Ok(command) => {
                        self.edits.quiet = Some(until);
                        self.edits.apply(command);
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return None,
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
            if self.edits.check_words {
                self.check_words(cleaner)?;
            }
            if self.edits.dirty {
                self.compose(cleaner, &[])?;
                continue;
            }
            if self.edits.save {
                self.save()?;
                continue;
            }
            self.edits.apply(self.recv.recv().ok()?);
        }
    }

    /// Keep a closed or unreadable window's last good picture, and append only new windows.
    fn merge(&mut self, target: Option<Shot>, fresh: Vec<ShotBody>) {
        // A closed window is absent from the new inventory altogether.
        if let Some(old) = self
            .shots
            .iter_mut()
            .find(|s| Some(s.offer.shot) == target && s.body.is_some())
        {
            old.offer.retake = Some(NoPicture::NotReadable);
        }
        for mut shot in fresh {
            if let Some(old) = self
                .shots
                .iter_mut()
                .find(|s| s.offer.shot == shot.offer.shot)
            {
                if old.body.is_some() {
                    let Some(body) = &shot.body else {
                        old.offer.retake = shot.offer.picture.err();
                        continue;
                    };
                    // A narrower replacement can pass capture but fail to fit its caption.
                    // Keep the old image until the new one can actually be offered.
                    let words = self
                        .clean
                        .as_ref()
                        .filter(|_| !self.edits.words.trim().is_empty());
                    let Some(picture) = attempt(|| body.caption(words)).flatten() else {
                        old.offer.retake = Some(NoPicture::NotReadable);
                        continue;
                    };
                    shot.offer.picture = Ok(Some(picture));
                }
                *old = shot;
            } else {
                self.shots.push(shot);
            }
        }
        if let Some(id) = target
            && self
                .shots
                .iter()
                .any(|s| s.offer.shot == id && s.body.is_some())
            && !self.edits.include.contains(&id)
        {
            self.edits.include.push(id);
        }
        self.edits.retaken = true;
    }

    /// Keep only the covered body when excluded. An unchanged included picture is shared by Arc.
    fn paint(&mut self) {
        let words = self
            .clean
            .as_ref()
            .filter(|_| !self.edits.words.trim().is_empty());
        for shot in &mut self.shots {
            let Some(body) = &shot.body else { continue };
            if !self.edits.include.contains(&shot.offer.shot) {
                shot.offer.picture = Ok(None);
            } else if self.edits.repaint || !matches!(shot.offer.picture, Ok(Some(_))) {
                if let Some(picture) = attempt(|| body.caption(words)).flatten() {
                    shot.offer.picture = Ok(Some(picture));
                } else {
                    shot.offer.picture = Err(NoPicture::NotReadable);
                    shot.body = None;
                    self.edits.include.retain(|id| *id != shot.offer.shot);
                    self.edits.retaken = true;
                }
            }
        }
        self.edits.repaint = false;
    }

    /// Budget for every photographed window. Include only selected charts in the actual file.
    fn charts(&mut self, all: bool) -> Option<()> {
        let snap = self.snapshot.as_mut()?;
        let i = &mut snap.input;
        i.charts.clear();
        for shot in &self.shots {
            if (all || self.edits.include.contains(&shot.offer.shot))
                && shot.body.is_some()
                && let Some(chart) = &shot.chart
            {
                i.charts.push(chart.as_fact());
            }
        }
        Some(())
    }

    /// Recheck transferred words even when an incident already had the same text.
    /// A settings change before save also invalidates the caption and file together.
    fn check_words(&mut self, cleaner: &mut Cleaner) -> Option<()> {
        if !std::mem::take(&mut self.edits.check_words) {
            return Some(());
        }
        if let Some(current) = self.current
            && let Some(changed) = current()?
        {
            let known = std::sync::Arc::make_mut(&mut self.snapshot.as_mut()?.known);
            history::include(known, changed);
            cleaner.refresh(known.clone()).ok()?;
            self.refreshed = true;
            self.clean_logs(cleaner);
            self.edits.dirty = true;
        }
        let snap = self.snapshot.as_mut()?;
        snap.input.words.clone_from(&self.edits.words);
        let next = compose::clean_words(&snap.input, cleaner);
        if self
            .clean
            .as_ref()
            .is_none_or(|old| old.text() != next.text())
        {
            self.edits.repaint = true;
            self.edits.dirty = true;
        }
        self.clean = Some(next);
        Some(())
    }

    /// Retire the entire result if anything changed while encoding or composing.
    fn compose(&mut self, cleaner: &mut Cleaner, pending: &[Source]) -> Option<()> {
        let rev = self.edits.rev;
        self.check_words(cleaner)?;
        self.edits.dirty = false;
        let i = &mut self.snapshot.as_mut()?.input;
        if self.clean.is_none() || i.words != self.edits.words {
            i.words.clone_from(&self.edits.words);
            self.clean = Some(compose::clean_words(i, cleaner));
        }
        self.paint();
        self.charts(false)?;
        let snap = self.snapshot.as_ref()?;
        let i = &snap.input;
        let report =
            compose::with_display(i, cleaner, &self.logs, self.clean.as_ref()?, &snap.display);
        self.drain()?;
        if self.edits.dirty {
            return Some(());
        }
        if self.edits.retaken {
            self.offers()?;
            self.edits.retaken = false;
        }
        let pictures = self
            .edits
            .include
            .iter()
            .filter_map(|&id| {
                let s = self.shots.iter().find(|s| s.offer.shot == id)?;
                Some((id, s.offer.picture.as_ref().ok()?.clone()?))
            })
            .collect();
        let preview = Preview {
            file_name: store::file_name(self.snapshot.as_ref()?.input.pressed_at).into(),
            cores_total: self.cores_total,
            cores_done: self.cores_total.saturating_sub(
                pending
                    .iter()
                    .filter(|s| matches!(s, Source::Core(_)))
                    .count(),
            ),
            text: report.text.into(),
            sections: report.sections.into(),
            pending: pending.to_vec(),
            incomplete: self
                .logs
                .iter()
                .filter(|b| b.state != CoverageState::Whole)
                .map(|b| {
                    let issue = if b.state == CoverageState::Cut && b.notes.size_only {
                        LogIssue::Limited
                    } else {
                        LogIssue::Warning(b.state)
                    };
                    (b.source, issue)
                })
                .collect(),
        };
        self.send.publish(rev, pictures, preview.clone())?;
        self.preview = pending.is_empty().then_some(preview);
        Some(())
    }

    /// Recheck the command queue immediately before reserving a folder.
    fn save(&mut self) -> Option<()> {
        self.drain()?;
        if self.edits.dirty || !self.edits.save {
            return Some(());
        }
        self.edits.save = false;
        let preview = self.preview.as_ref()?;
        let rev = self.edits.rev;
        let images: Vec<_> = self
            .edits
            .include
            .iter()
            .filter_map(|id| {
                self.shots
                    .iter()
                    .find(|s| s.offer.shot == *id)?
                    .offer
                    .picture
                    .as_ref()
                    .ok()?
                    .as_ref()
                    .map(|p| p.png.as_ref())
            })
            .collect();
        if images.len() != self.edits.include.len() {
            return self
                .send
                .send(Update::SaveFailed(rev, store::SaveError::Other))
                .ok();
        }
        let update = match store::save(
            self.snapshot.as_ref()?.input.pressed_at,
            &preview.text,
            &images,
            self.edits.pinned,
        ) {
            Ok(saved) => {
                let paths = saved
                    .pictures
                    .iter()
                    .chain(std::iter::once(&saved.text))
                    .cloned()
                    .collect();
                Update::Saved(rev, saved, paths)
            }
            Err(err) => Update::SaveFailed(rev, err),
        };
        self.send.send(update).ok()
    }
}
