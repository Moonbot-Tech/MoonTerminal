//! Admit a scale against the same physical client area at preview and at commit.

use gpui::{App, Context, Entity, Window};
use moon_core::config::presets::edit::scale::{MIN, ScaleRoom};

use super::{Editor, EditorEvent, Shell, gate, preferences};
use crate::{
    chrome::{lite::LiteView, terminal_chrome::ScaleProbe},
    controls::toolbar,
    design,
};

/// The page owns its explanation even when a write failure occupies the strip.
#[derive(Default)]
pub(super) struct ScaleFit {
    pub(super) limit: Option<u16>,
    pub(super) limited: bool,
    measured: Option<Box<ScaleProbe>>,
    pending: Option<Pending>,
}

/// A new copy name or an unpainted resize may require layout before writing.
struct Pending {
    request: Box<ScaleProbe>,
    copy: Option<String>,
}

/// The native client area is stable across content zoom. The editor strip leaves on save
/// and the pane scrolls independently of the two compact rows, toolbar and status line.
fn probe(shell: &Shell, name: &str, lite: &LiteView, window: &Window, cx: &App) -> ScaleProbe {
    let viewport = window.viewport_size();
    let zoom = window.content_zoom();
    let width = toolbar::fixed_width(&shell.backend, &shell.group, lite, cx);
    let height = 2. * design::header_height(cx) + design::toolbar_height(cx) + design::STATUS_H;
    let room = ScaleRoom {
        available: [
            viewport.width.as_f32() * zoom,
            viewport.height.as_f32() * zoom,
        ],
        fixed: [width, height],
    };
    ScaleProbe::new(
        room,
        shell.backend.read(cx),
        &shell.group,
        name,
        shell.updater.read(cx).state(),
        lite,
        cx,
    )
}

/// Save As may have a different name. Undo, a kept draft and a resize can also land
/// between renders, so the last paint's limit is never sufficient authority for Done.
pub(super) fn before_save(
    shell: &Shell,
    editor: &Entity<Editor>,
    name: &str,
    as_copy: bool,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let draft = &editor.read(cx).record.draft;
    if draft.look().scale().is_none() {
        return true;
    }
    let lite = preferences::draft_lite(&shell.group, draft.section("lite")).unwrap_or_else(|| {
        LiteView::resolve(
            shell.backend.read(cx),
            &shell.group,
            window.window_handle(),
            cx,
        )
    });
    let request = probe(shell, name, &lite, window, cx);
    if editor.read(cx).scale.measured.as_deref() == Some(&request) {
        return editor.update(cx, |e, cx| e.commit_scale(cx));
    }
    // GPUI only permits intrinsic layout inside a rendered view. Freeze input until
    // the shell has measured the new captions, then repeat all normal save checks.
    editor.update(cx, |e, cx| {
        e.saving = true;
        e.scale.pending = Some(Pending {
            request: Box::new(request),
            copy: as_copy.then(|| name.to_owned()),
        });
        cx.notify();
    });
    window.refresh();
    false
}

/// Refit a restored choice even if the previous frame already priced this room.
pub(super) fn preview(
    shell: &Shell,
    editor: &Entity<Editor>,
    lite: &LiteView,
    window: &mut Window,
    cx: &mut Context<Shell>,
) {
    let current = editor.read(cx);
    if current.saving {
        if current.scale.pending.is_some() {
            finish_measurement(editor, window, cx);
        }
        return;
    }
    let request = probe(shell, &current.name, lite, window, cx);
    let limit = if current.scale.measured.as_deref() == Some(&request) {
        current.scale.limit
    } else {
        let limit = request.measure(window, cx);
        editor.update(cx, |e, _| e.scale.measured = Some(Box::new(request)));
        limit
    };
    editor.update(cx, |e, cx| e.fit_scale(limit, cx));
}

/// Never start persistence or update the shell while rendering it. A closed or
/// replaced editor cannot authorize the pending save on its successor's behalf.
fn finish_measurement(editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Shell>) {
    let Some(pending) = editor.update(cx, |e, _| e.scale.pending.take()) else {
        return;
    };
    let limit = pending.request.measure(window, cx);
    editor.update(cx, |e, _| {
        e.scale.measured = Some(pending.request);
        e.scale.limit = limit;
    });
    let owner = cx.weak_entity();
    let editor = editor.clone();
    window.defer(cx, move |window, cx| {
        let _ = owner.update(cx, |shell, cx| {
            if shell.editing.as_ref() != Some(&editor) {
                return;
            }
            editor.update(cx, |e, cx| {
                e.saving = false;
                cx.notify();
            });
            if let Some(name) = pending.copy {
                super::session::save_as(shell, name, window, cx);
            } else {
                super::session::save(shell, window, cx);
            }
        });
    });
}

impl Editor {
    /// A refusal must survive an unrelated typing or write error in the strip.
    pub(super) fn report_limit(&mut self, limited: bool, cx: &mut Context<Self>) {
        if self.scale.limited != limited {
            self.scale.limited = limited;
            cx.notify();
        }
    }

    /// Resizing a window never changes history. Keep a refused pointer request visible
    /// at the last tick until the room grows or the user chooses another value.
    /// Return whether the requested zoom exceeds the current room.
    fn fit_scale(&mut self, limit: Option<u16>, cx: &mut Context<Self>) -> bool {
        let grew = limit > self.scale.limit;
        self.scale.limit = limit;
        let current = self.record.draft.look().scale();
        let clipped = current.is_some_and(|s| limit.is_none_or(|max| s > max));
        let ceiling = clipped.then_some(limit.unwrap_or(MIN));
        if gate::set_preview_limit(&self.backend, self.window, ceiling, cx) {
            cx.notify();
        }
        if clipped || grew || current != limit {
            self.report_limit(clipped, cx);
        }
        clipped
    }

    /// Only Done and Save As may replace the requested zoom with the fitted value.
    /// When no tick fits, keep the draft intact and reveal the reason beside the slider.
    fn commit_scale(&mut self, cx: &mut Context<Self>) -> bool {
        let clipped = self.fit_scale(self.scale.limit, cx);
        let Some(maximum) = self.scale.limit else {
            cx.emit(EditorEvent::ScaleRefused);
            return false;
        };
        if clipped {
            if let Err(why) = self.record.draft.fit_scale(maximum) {
                self.refuse(why, cx);
                return false;
            }
            self.remember(cx);
        }
        true
    }
}
