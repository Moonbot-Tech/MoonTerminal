//! Compose the actual row in placement order. The frame and the free drag area have no buttons
//! in the editor. The pinned update position separates the two sides even when it has no offer.

use moon_core::config::presets::sections::bars::controls::{self, *};

use super::*;

#[cfg(test)]
mod tests;

/// A row before the two in-flow drag handles and native window controls are added.
pub(super) struct Controls {
    pub selectors: Div,
    pub trading: Div,
    pub manual: Option<AnyElement>,
    pub update: Option<Div>,
    pub ambient: Vec<AnyElement>,
    pub fit: HeaderFit,
    pub continuation: Vec<Div>,
}

/// A placement keeps all variants until the real available width is known.
struct Entry<'a> {
    key: &'a str,
    place: &'a str,
    after_update: bool,
    face: Drawn,
    sizes: Option<Box<crate::controls::toolbar::PlacedSizes>>,
    form: usize,
    width: f32,
    required: bool,
    folded: bool,
}

impl Entry<'_> {
    /// Prefer complete labels. Some controls have several forms of the same width.
    fn choose(&mut self, room: f32) {
        self.form = 0;
        self.width = self.face.width.ceil();
        for (index, (width, _)) in self.face.folded.iter().enumerate() {
            if self.width <= room {
                break;
            }
            if width.ceil() < self.width {
                self.form = index + 1;
                self.width = width.ceil();
            }
        }
    }

    /// The original layout relies on intrinsic sizes. Edited strips reserve the measured width
    /// so whole controls, including visitors, move to the menu together.
    fn mount(self, lite: &LiteView, edited: bool, cx: &App) -> AnyElement {
        let body = self.face.mount_form(self.form).expect("chosen header form");
        let body = match self.key {
            PRESET => lite.mark_target(crate::tour::TourTarget::Presets, body, cx),
            STOP => lite.mark_target(crate::tour::TourTarget::StopLoss, body, cx),
            key => match LiteControl::from_key(key) {
                Some(control) => lite.mark(control, body, cx),
                None => body,
            },
        };
        let body = lite.editor_button(self.place, body);
        if !edited {
            return body;
        }
        let place = self.place.to_owned();
        h_flex()
            .flex_none()
            .items_center()
            .when(!matches!(self.key, MODE | PRESET), |row| {
                row.w(px(self.width))
            })
            .debug_selector(move || format!("header-place:{place}"))
            .child(body)
            .into_any_element()
    }
}

/// Temporary reveals keep the stored order. A moved control stays with its host unless
/// an external settings request found no mounted gear anywhere in the window.
fn placements(lite: &LiteView, pin_gear: bool) -> Vec<(&str, &str, Option<usize>)> {
    let mut list: Vec<_> = lite
        .row(&BarId::Header)
        .iter()
        .filter(|item| item.shown())
        .map(|item| (item.key(), item.place().as_str(), item.count()))
        .collect();
    for control in LiteControl::ALL {
        let key = control.key();
        let reveal = lite.revealed_only(control) || (pin_gear && key == GEAR);
        if controls::home(key) != Some(BarId::Header)
            || !reveal
            || list.iter().any(|(shown, ..)| *shown == key)
        {
            continue;
        }
        let next = controls::catalog()
            .skip_while(|candidate| *candidate != key)
            .skip(1)
            .find_map(|candidate| list.iter().position(|(shown, ..)| *shown == candidate));
        list.insert(next.unwrap_or(list.len()), (key, key, None));
    }
    list
}

/// The compact title line carries just the selectors, a drag handle and the system buttons.
/// Budget the bottom line independently of the title line in that case.
fn fit_stored(
    entries: &mut [Entry<'_>],
    selectors: f32,
    width: f32,
    p: MoonPalette,
    window: &mut Window,
    cx: &mut App,
) -> (HeaderFit, Vec<usize>) {
    let brand = fit::natural_width(
        "measure-mark",
        header_brand(div(), false, p, cx),
        window,
        cx,
    );
    let controls = fit::window_controls_width(cx);
    let normal_gap = design::ui_value(cx, design::CHROME_GAP);
    let frame = brand
        + selectors
        + 1.
        + controls
        + design::ui_value(cx, design::titlebar_leading_inset() + design::HEADER_PAD_X)
        + 5. * normal_gap;
    let more = design::glyph_btn_w(cx).ceil();
    let required = entries
        .iter()
        .filter(|entry| entry.required)
        .map(|entry| entry.face.minimum_width() + normal_gap)
        .sum::<f32>();
    let stacked = design::header_stacked(cx, width) || frame + required + more > width;
    let gap = if stacked {
        design::ui_value(cx, header_row::COMPACT_PAD)
    } else {
        normal_gap
    };
    let mut room = width - if stacked { brand + 4. * gap } else { frame };
    // Count one gap per control, including the first after the spacer or the last before
    // window controls. The empty section's existing gap is a small reserve for rounding.
    let mut used = entries.iter().map(|entry| entry.width + gap).sum::<f32>();
    let wordmark = !stacked && used + design::header_wordmark_width(cx) <= room;
    if wordmark {
        room -= design::header_wordmark_width(cx);
    }
    for entry in entries.iter_mut().rev() {
        if used <= room {
            break;
        }
        used -= entry.width;
        entry.choose(room - used);
        used += entry.width;
    }
    let breaks = if used > room {
        fold_tail(entries, room, width, gap, more)
    } else {
        Vec::new()
    };
    (
        HeaderFit {
            stacked,
            wordmark,
            ..Default::default()
        },
        breaks,
    )
}

/// Keep one of each mandatory action at its stored index. At a zoom where even their minimum
/// forms cannot coexist on the lower line, start another line between actions. The menu takes
/// a suffix of the optional items only, even when they precede an indispensable control.
fn fold_tail(entries: &mut [Entry<'_>], room: f32, width: f32, gap: f32, more: f32) -> Vec<usize> {
    let reserved = if entries.iter().any(|e| !e.required) {
        more + gap
    } else {
        0.
    };
    let mut mandatory = entries
        .iter()
        .filter(|e| e.required)
        .map(|e| e.width + gap)
        .sum::<f32>();
    if mandatory + reserved > room
        && let Some(entry) = entries.iter_mut().find(|e| e.required && e.sizes.is_some())
        && let Some(sizes) = &entry.sizes
    {
        mandatory -= entry.width;
        sizes.shorten(&mut entry.face, room - reserved - mandatory);
        entry.width = entry.face.width;
        entry.form = 0;
        mandatory += entry.width;
    }
    let mut left = room - reserved - mandatory;
    for entry in entries.iter_mut().filter(|e| !e.required) {
        left -= entry.width + gap;
        entry.folded = left < 0.;
    }
    let mut breaks = Vec::new();
    if mandatory + reserved > room {
        let mut line = room - reserved;
        for (index, entry) in entries.iter().filter(|e| e.required).enumerate() {
            if entry.width + gap > line {
                breaks.push(index);
                line = width - 2. * gap - reserved;
            }
            line -= entry.width + gap;
        }
    }
    breaks
}

/// The menu holds actual controls. It wraps between buttons and scrolls vertically so a long
/// preset is usable at minimum width and high zoom. Child popovers own their own dismissal.
fn overflow(
    tail: Vec<Entry<'_>>,
    lite: &LiteView,
    p: MoonPalette,
    window: &Window,
    cx: &App,
) -> AnyElement {
    if let Some(editor) = &lite.editor {
        let ids = tail
            .iter()
            .map(|entry| moon_core::config::presets::sections::bars::PlaceId(entry.place.into()))
            .collect();
        return div()
            .flex_none()
            .debug_selector(|| "header-more".into())
            .child(editor.more(
                lite,
                "header",
                ids,
                placements::more_button("header-more-button", p, cx),
                window,
                cx,
            ))
            .into_any_element();
    }
    let gap = design::ui_px(cx, design::CHROME_GAP);
    let inset = (design::ui_px(cx, design::HEADER_PAD_X) + gap) * 2.;
    let viewport = window.viewport_size();
    let width = (viewport.width - inset).max(design::action_control_h_px(cx));
    let height = (viewport.height - design::header_height_px(cx) * 2. - inset)
        .max(design::action_control_h_px(cx));
    let reveal = tail.iter().find_map(|entry| lite.pointing_at(entry.key));
    let mut keys = Vec::with_capacity(tail.len());
    let mut total = px(0.);
    let children: Vec<_> = tail
        .into_iter()
        .map(|mut entry| {
            keys.push(entry.face.anchor.key.clone());
            entry.choose(width.as_f32());
            total += px(entry.width) + gap;
            entry.mount(lite, true, cx)
        })
        .collect();
    let width = width.min(total - gap);
    let body = h_flex()
        .id("header-overflow-controls")
        .w(width)
        .max_h(height)
        .overflow_y_scroll()
        .flex_wrap()
        .items_center()
        .gap(gap)
        .children(children);
    let button = placements::more_button("header-more-button", p, cx);
    let trigger = div()
        .flex_none()
        .debug_selector(|| "header-more".into())
        .child(placements::overflow(
            "header-overflow",
            button,
            body,
            Some(width.as_f32()),
            keys,
        ))
        .into_any_element();
    match reveal {
        Some(control) => lite.mark(control, trigger, cx),
        None => trigger,
    }
}

/// Ask each owner for a real face. Header-only legacy dividers and strategy stretch are applied
/// here, outside the shared controls, so they cannot follow a visitor or fence off a hidden item.
pub(super) fn compose(
    request: &Header<'_>,
    native: &Native<'_>,
    p: MoonPalette,
    window: &mut Window,
    cx: &mut App,
) -> Controls {
    let lite = request.lite;
    let mut fit = native.needs.fit(request.width, lite, cx);
    let mut selectors = design::chrome_section(cx);
    let mut entries = Vec::new();
    let mut after_update = false;
    let mut required = std::collections::HashSet::from(REQUIRED);
    if request.pin_gear {
        required.insert(GEAR);
    }
    let list = placements(lite, request.pin_gear);
    let visitors = placements::RowControls::for_rows(lite);
    let sizes = placements::reserved_index(SIZES, list.iter().map(|&(key, _, count)| (key, count)));
    for (index, (key, place, count)) in list.into_iter().enumerate() {
        if matches!(key, LOGO | WINDOW_BUTTONS) {
            continue;
        }
        after_update |= key == UPDATE;
        if !native.edited && LiteControl::from_key(key).is_some_and(|control| !control.fits(&fit)) {
            continue;
        }
        let host = ControlHost {
            window: window.window_handle(),
            group: request.group,
            row: &BarId::Header,
            host: BarId::Header.as_str(),
            place,
            count,
            tab: None,
        };
        let mut placed_sizes = None;
        let face = if key == SIZES {
            let editing = request
                .size_edit
                .filter(|cell| {
                    cell.place
                        .as_ref()
                        .is_some_and(|p| p.id().as_str() == place)
                })
                .map(|cell| cell.index);
            let Some(start) = request.size_origins.get(place) else {
                continue;
            };
            crate::controls::toolbar::header_sizes(
                visitors.trade(&host, request.backend, cx),
                &host,
                request.backend,
                &request.shell,
                editing,
                start.clone(),
                cx,
            )
            .map(|(face, strip)| {
                placed_sizes = Some(strip);
                face
            })
        } else if controls::home(key) == Some(BarId::Header) {
            if placements::unavailable(key, request.group, request.backend, cx).is_some() {
                continue;
            }
            host.header_control(
                key,
                request.backend,
                Some(&request.shell),
                Some(native),
                p,
                cx,
            )
        } else {
            visitors.draw(key, host, request.backend, Some(&request.shell), p, cx)
        };
        let Some(face) = face else { continue };
        let keep = match key {
            SIZES => sizes == Some(index),
            UPDATE => true,
            _ => required.remove(key),
        };
        let mut entry = Entry {
            key,
            place,
            after_update,
            width: face.width.ceil(),
            face,
            sizes: placed_sizes,
            form: 0,
            required: keep,
            folded: false,
        };
        if matches!(key, MODE | PRESET) {
            selectors = selectors.child(entry.mount(lite, native.edited, cx));
            continue;
        }
        if !native.edited
            && ((key == BALANCE && !fit.total) || (key == "header.ticker" && !fit.deltas))
        {
            entry.choose(0.);
        }
        entries.push(entry);
    }
    let mut breaks = Vec::new();
    if native.edited {
        (fit, breaks) = fit_stored(
            &mut entries,
            native.needs.selectors,
            request.width,
            p,
            window,
            cx,
        );
    }
    let mut controls = Controls {
        selectors,
        trading: design::chrome_section(cx),
        manual: None,
        update: None,
        ambient: Vec::new(),
        continuation: Vec::new(),
        fit,
    };
    let mut tail = Vec::new();
    let mut breaks = breaks.into_iter().peekable();
    let mut placed = 0;
    for entry in entries {
        if entry.folded {
            tail.push(entry);
            continue;
        }
        if breaks.next_if_eq(&placed).is_some() {
            let gap = design::ui_px(cx, header_row::COMPACT_PAD);
            controls.continuation.push(
                h_flex()
                    .flex_none()
                    .w_full()
                    .h(design::header_height_px(cx))
                    .gap(gap)
                    .px(gap)
                    .items_center()
                    .bg(rgb(p.shell_high)),
            );
        }
        placed += 1;
        let key = entry.key;
        let right = entry.after_update;
        let body = entry.mount(lite, native.edited, cx);
        if let Some(line) = controls.continuation.last_mut() {
            line.extend([body]);
        } else if key == UPDATE {
            controls.update = Some(h_flex().flex_none().child(body));
        } else if right {
            if !native.edited && !controls.ambient.is_empty() {
                controls
                    .ambient
                    .push(design::chrome_divider(cx, p).into_any_element());
            }
            controls.ambient.push(body);
        } else if !native.edited && key == STRATEGY {
            controls.manual = Some(
                h_flex()
                    .min_w_0()
                    .gap(design::ui_px(cx, design::CHROME_GAP))
                    .items_center()
                    .child(design::chrome_divider(cx, p))
                    .child(body)
                    .into_any_element(),
            );
        } else {
            controls.trading = controls
                .trading
                .when(!native.edited && key == BALANCE, |row| {
                    row.child(design::chrome_divider(cx, p))
                })
                .child(body);
        }
    }
    if !tail.is_empty() {
        let menu = overflow(tail, lite, p, window, cx);
        if let Some(line) = controls.continuation.last_mut() {
            line.extend([menu]);
        } else {
            controls.ambient.push(menu);
        }
    }
    controls
}
