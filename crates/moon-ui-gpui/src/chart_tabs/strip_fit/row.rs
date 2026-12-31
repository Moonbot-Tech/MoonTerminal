//! The dock and a detached title bar share the ordered list, including repeated foreign controls.
//! Native rows keep their sections. In an edited row, timeframes go to More before other faces.

#[cfg(test)]
mod tests;

use gpui::*;
use moon_core::config::presets::sections::bars::{BarId, PlaceId, controls};
use moon_ui::MoonPalette;

use super::{StripFold, StripNeeds, StripRoom};
use crate::{
    Backend,
    chart_tabs::{
        lite,
        placed::{FigForm, Owner},
    },
    chrome::{
        controls::{self as chrome, ControlHost, Drawn},
        lite::{LiteControl, LiteView},
    },
    design,
    shell::Shell,
};

/// Empty legacy sections contribute neither a gap nor a divider. An edited list occupies just
/// the measured flexible region, leaving both hosts' fixed window controls untouched.
#[derive(Default)]
pub(in crate::chart_tabs) struct Parts {
    pub folding: Vec<AnyElement>,
    pub coin_search_el: Option<AnyElement>,
    pub all_cores_btn: Option<AnyElement>,
    pub view_items: Vec<AnyElement>,
}

/// What to paint this frame. A chart being rendered must never resolve itself through the backend.
pub(in crate::chart_tabs) struct Row<'a> {
    pub backend: &'a Entity<Backend>,
    pub group: &'a str,
    pub host: &'a str,
    pub owner: Owner,
    pub lite: &'a LiteView,
    pub needs: StripNeeds,
    pub fold: StripFold,
    pub all_cores_on: bool,
    pub new_tab: bool,
}

/// A transient reveal has a key but no saved item. The original slot id always wins for real items.
struct Request<'a> {
    key: &'a str,
    place: &'a str,
    count: Option<usize>,
}

impl Row<'_> {
    /// An active all-core history scope needs a way back whenever no placement supplies it.
    fn requests(&self) -> Vec<Request<'_>> {
        let list = self.lite.row(&BarId::Chart);
        let mut places: Vec<_> = list
            .iter()
            .filter(|item| item.shown())
            .map(|item| Request {
                key: item.key(),
                place: item.place().as_str(),
                count: item.count(),
            })
            .collect();
        // The layout already contains every persistent control in order. Only
        // a transient reveal, history scope or search can add a missing one.
        if !self.all_cores_on && !self.new_tab && !self.lite.has_temporary_controls() {
            return places;
        }
        // Only inherited lists project visibility from Lite. Native geometry also applies
        // to an unchanged chart in an otherwise edited preset.
        let inherited = !self.lite.stored();
        let native = self.lite.is_native(&BarId::Chart);
        let configured = places.len();
        for key in controls::catalog().filter(|k| controls::home(k) == Some(BarId::Chart)) {
            if places.iter().any(|r| r.key == key) {
                continue;
            }
            let show = if key == controls::TIMEFRAMES {
                inherited && self.lite.timeframes()
            } else {
                LiteControl::from_key(key).is_some_and(|control| {
                    (inherited && self.lite.shows(control))
                        || (self.all_cores_on
                            && key == controls::ALL_CORES
                            && !self
                                .lite
                                .placements()
                                .items()
                                .any(|(_, item)| item.key() == key))
                        || (!self.lite.moved(control)
                            && (self.lite.flashing(control) || self.lite.held(control)))
                        || (self.new_tab && control == LiteControl::ChartCoinSearch)
                })
            };
            if show {
                places.push(Request {
                    key,
                    place: key,
                    count: None,
                });
            }
        }
        if native && places.len() != configured {
            // Temporary reveals must return to the same group as in Full mode.
            places.sort_by_key(|r| controls::catalog().position(|k| k == r.key));
        } else if !native && self.new_tab {
            // A duplicate with a generated id does not own the original input's focus handle.
            let key = LiteControl::ChartCoinSearch.key();
            if !places.iter().any(|r| r.place == key) {
                places.push(Request {
                    key,
                    place: key,
                    count: None,
                });
            }
        }
        places
    }

    /// Build every face exactly once. Native charts use the current lease, other controls retain
    /// their original guards, presence rules and callbacks through the shared dispatcher.
    fn build(
        &self,
        visitors: &chrome::RowControls,
        req: &Request<'_>,
        window: &Window,
        shell: Option<&Entity<Shell>>,
        p: MoonPalette,
        cx: &App,
    ) -> Option<Drawn> {
        let host = ControlHost {
            window: window.window_handle(),
            group: self.group,
            row: &BarId::Chart,
            host: self.host,
            place: req.place,
            count: req.count,
            tab: None,
        };
        let key = req.key;
        let native = self.lite.is_native(&BarId::Chart);
        if key == controls::GATHER || (!native && controls::home(key) != Some(BarId::Chart)) {
            if key == controls::GATHER && native && matches!(self.owner, Owner::Detached(..)) {
                return None;
            }
            return visitors.draw(key, host, self.backend, shell, p, cx);
        }
        if chrome::unavailable(key, self.group, self.backend, cx).is_some() {
            return None;
        }
        let form = if !native {
            None
        } else if key == controls::FIGURES {
            Some(self.fold.tools()?)
        } else if key == controls::TIMEFRAMES && !self.fold.shows_timeframes() {
            return None;
        } else {
            Some(FigForm::Buttons)
        };
        host.chart_face(key, self.owner.clone(), form, p, cx)
    }

    /// Keep a toolbar's original mark for the tour and for temporary Lite reveals.
    fn mark(&self, req: &Request<'_>, child: AnyElement, cx: &App) -> AnyElement {
        let child = self.lite.editor_button(req.place, child);
        let tag = if req.key == controls::TIMEFRAMES && self.lite.is_native(&BarId::Chart) {
            Some(LiteControl::ChartCandles)
        } else {
            LiteControl::from_key(req.key)
        };
        match tag {
            Some(control) => self.lite.mark(control, child, cx),
            None => child,
        }
    }

    /// The only ordering pass, shared by a window and its detached charts.
    pub(in crate::chart_tabs) fn paint(
        self,
        room: &StripRoom,
        window: &mut Window,
        cx: &mut App,
        ends_search: Option<impl Fn(&MouseDownEvent, &mut Window, &mut App) + Clone + 'static>,
    ) -> Parts {
        let p = MoonPalette::active(cx);
        let shell = window
            .root::<moon_ui::Root>()
            .flatten()
            .and_then(|root| root.read(cx).view().clone().downcast::<Shell>().ok());
        let visitors = chrome::RowControls::for_rows(self.lite);
        if !self.lite.is_native(&BarId::Chart) {
            visitors.watch_chart(self.group, self.host, self.backend, self.lite, window, cx);
        }
        let faces = self.requests().into_iter().filter_map(|req| {
            self.build(&visitors, &req, window, shell.as_ref(), p, cx)
                .map(|face| (req, face))
        });
        let mut parts = Parts::default();
        if !self.lite.is_native(&BarId::Chart) {
            let mut faces: Vec<_> = faces.collect();
            // Use the fixed search section while + owns the input. Its real width comes out
            // of the next measurement and a closed popover can never hide the focused field.
            if self.new_tab
                && let Some(i) = faces
                    .iter()
                    .position(|(r, _)| r.place == LiteControl::ChartCoinSearch.key())
            {
                let (req, face) = faces.remove(i);
                parts.coin_search_el = face.mount(false).map(|child| self.mark(&req, child, cx));
            }
            let gap = design::ui_value(cx, design::CHROME_GAP);
            let rules = if matches!(self.owner, Owner::Detached(..)) {
                2. * (gap + 1.)
            } else {
                0.
            };
            let budget = room.list_width(self.needs) - rules;
            let forms = fit(&faces, budget, gap, design::micro_control_h_value(cx));
            let mut hidden = Vec::new();
            let mut ids = Vec::new();
            let mut reveal = None;
            for ((req, mut face), form) in faces.into_iter().zip(forms) {
                // In a custom order the field can be between any two faces, even in More.
                // Keep the search fields themselves free to take focus.
                if let Some(end) = &ends_search
                    && req.key != LiteControl::ChartCoinSearch.key()
                {
                    let guard = |child| {
                        div()
                            .flex_none()
                            .capture_any_mouse_down(end.clone())
                            .child(child)
                            .into_any_element()
                    };
                    face.body = guard(face.body);
                    face.folded = face
                        .folded
                        .into_iter()
                        .map(|(width, child)| (width, guard(child)))
                        .collect();
                }
                let Some(form) = form else {
                    reveal = reveal.or_else(|| self.lite.pointing_at(req.key));
                    if self.lite.editor.is_some() {
                        ids.push(PlaceId(req.place.into()));
                    }
                    hidden.push(face);
                    continue;
                };
                if let Some(child) = face.mount_form(form) {
                    let child = self.mark(&req, child, cx);
                    parts.folding.push(
                        div()
                            .debug_selector(|| req.place.to_owned())
                            .flex_none()
                            .child(child)
                            .into_any_element(),
                    );
                }
            }
            if !hidden.is_empty() {
                let key = SharedString::from(format!("chart-more-{}", self.host));
                let more = if let Some(editor) = &self.lite.editor {
                    editor.more(
                        self.lite,
                        key,
                        ids,
                        Drawn::more_trigger("row-more", p),
                        window,
                        cx,
                    )
                } else {
                    Drawn::overflow(key, hidden, window.viewport_size().height, cx)
                };
                let more = match reveal {
                    Some(control) => self.lite.mark(control, more, cx),
                    None => more,
                };
                parts.folding.push(
                    div()
                        .debug_selector(|| "chart-more".into())
                        .flex_none()
                        .child(more)
                        .into_any_element(),
                );
            }
            return parts;
        }
        let mut folding = Vec::new();
        for (req, face) in faces {
            let Some(child) = face.mount(false) else {
                continue;
            };
            let child = self.mark(&req, child, cx);
            match req.key {
                controls::TIMEFRAMES | controls::FIGURES => folding.push(Some(child)),
                controls::ALL_CORES => parts.all_cores_btn = Some(child),
                key if key == LiteControl::ChartCoinSearch.key() => {
                    parts.coin_search_el = Some(child)
                }
                _ => parts.view_items.push(child),
            }
        }
        parts.folding = lite::join_sections(folding, p, cx);
        parts
    }
}

/// Start with each smallest face, then reserve More only if a placement must leave.
/// Drop timeframes first, from the right within each priority. Spend the spare width
/// in display order. Both lists retain the stored order, including repeated controls.
fn fit(faces: &[(Request<'_>, Drawn)], width: f32, gap: f32, more: f32) -> Vec<Option<usize>> {
    let mut forms = vec![Some(0); faces.len()];
    let used = faces
        .iter()
        .map(|(_, face)| face.minimum_width())
        .sum::<f32>()
        + gap * faces.len().saturating_sub(1) as f32;
    let mut spare = width - used;
    if spare < 0. {
        spare -= gap + more;
        for timeframe in [true, false] {
            for ((req, face), form) in faces.iter().zip(&mut forms).rev() {
                if spare >= 0. {
                    break;
                }
                if (req.key == controls::TIMEFRAMES) == timeframe {
                    *form = None;
                    spare += face.minimum_width() + gap;
                }
            }
        }
    }
    for ((_, face), form) in faces.iter().zip(&mut forms) {
        let Some(form) = form else { continue };
        let minimum = face.minimum_width();
        let widths = std::iter::once(face.width).chain(face.folded.iter().map(|f| f.0));
        for (index, width) in widths.enumerate() {
            let extra = width.ceil() - minimum;
            if extra <= spare {
                spare -= extra;
                *form = index;
                break;
            }
        }
    }
    forms
}
