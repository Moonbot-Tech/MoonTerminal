//! Fit the preset's trading row in list order and mount each placement exactly once.

use std::{borrow::Cow, rc::Rc};

use super::*;
use crate::chrome::controls::{self as placements, ControlHost, Drawn};
use crate::chrome::lite::LiteSection;
use moon_core::config::presets::sections::bars::{self, BarId, Item, controls};

/// Adjacent controls of one section share a gap. Only a trailing run of launchers moves
/// to the right edge, so a launcher dragged between two fields stays between them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Size,
    Leverage,
    Stop,
    Exit,
    Live,
    Markets,
    Tools,
    Settings,
    Visiting(LiteSection),
}

impl Section {
    /// Keep the native control groups even after the surrounding groups have moved.
    fn of(key: &str) -> Self {
        use LiteControl::*;
        match LiteControl::from_key(key) {
            Some(OwnTrade | SizeButtons) => Self::Size,
            Some(Leverage) => Self::Leverage,
            Some(TakeProfit | SellButtons) => Self::Exit,
            Some(Live) => Self::Live,
            Some(ProfitMonitor | Screener) => Self::Markets,
            Some(Strategies | Analytics) => Self::Tools,
            Some(Settings) => Self::Settings,
            Some(control) => Self::Visiting(control.section()),
            None if key == controls::STOP => Self::Stop,
            None => Self::Visiting(LiteSection::Header),
        }
    }

    /// The overflow trigger shares the Settings group.
    fn launcher(self) -> bool {
        matches!(self, Self::Markets | Self::Tools | Self::Settings)
    }

    /// A divider has one physical layout pixel and the same gap on both sides.
    fn spacing(self, previous: Option<Self>, gap: f32) -> f32 {
        match previous {
            None => 0.,
            Some(left) if left == self => gap,
            Some(_) => 2. * gap + 1.,
        }
    }
}

/// Retain the placement and all of its measured forms until the row has been fitted.
struct Entry<'a> {
    item: &'a Item,
    section: Section,
    count: Option<usize>,
    face: Drawn,
    sizes: Option<Box<PlacedSizes>>,
    form: usize,
    width: f32,
}

impl Entry<'_> {
    /// Keep the widest form that fits. Every alternative preserves the placement identity.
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

    /// Keep a full control intact when it moves between the strip and the overflow.
    fn mount(self, lite: &LiteView, cx: &App) -> AnyElement {
        let width = self.width;
        let body = self.face.mount_form(self.form).expect("measured form");
        let body = if self.item.key() == controls::STOP {
            lite.mark_target(crate::tour::TourTarget::StopLoss, body, cx)
        } else if let Some(control) = LiteControl::from_key(self.item.key()) {
            lite.mark(control, body, cx)
        } else {
            body
        };
        let place = self.item.place().clone();
        let body = lite.editor_button(place.as_str(), body);
        h_flex()
            .flex_none()
            .items_center()
            .w(px(width))
            .debug_selector(move || format!("trade-place:{}", place.as_str()))
            .child(body)
            .into_any_element()
    }
}

/// Measure exactly the section boundaries that will be painted, including More when present.
fn occupied(entries: &[Entry<'_>], gap: f32, more: Option<f32>) -> f32 {
    let mut previous = None;
    let mut width = 0.;
    for entry in entries {
        width += entry.width + entry.section.spacing(previous, gap);
        previous = Some(entry.section);
    }
    width + more.map_or(0., |w| w + Section::Settings.spacing(previous, gap))
}

/// Reserve the strip with the most slots, independent of which one was just clicked.
/// Equal counts (including uncounted controls) keep the last placement in the row.
fn required(entries: &[Entry<'_>]) -> Vec<usize> {
    controls::REQUIRED
        .into_iter()
        .filter_map(|key| {
            placements::reserved_index(
                key,
                entries.iter().map(|entry| (entry.item.key(), entry.count)),
            )
        })
        .collect()
}

/// Price the same reserved placements as the last contraction, including section dividers.
/// Each size strip can slide to any of the six slots selected by a key.
pub(super) fn fixed_width(
    backend: &Entity<Backend>,
    group: &str,
    lite: &LiteView,
    window: AnyWindowHandle,
    (values, selected): ([f64; 6], usize),
    cx: &App,
) -> f32 {
    let items = lite.row(&BarId::Trading);
    let keep = controls::REQUIRED.map(|key| {
        placements::reserved_index(key, items.iter().map(|item| (item.key(), item.count())))
    });
    let visitors = placements::RowControls::default();
    let mut previous = None;
    let mut width = 2. * design::ui_value(cx, design::HEADER_PAD_X);
    let mut more = false;
    for (index, item) in items.iter().enumerate().filter(|(_, item)| item.shown()) {
        if !keep.contains(&Some(index)) {
            more = true;
            continue;
        }
        let minimum = if item.key() == controls::SIZES {
            faces::size_minimum(values, selected, cx)
        } else if let Some(width) =
            visitors.fixed_width(item, &BarId::Trading, group, window, backend, cx)
        {
            width
        } else {
            continue;
        };
        let section = Section::of(item.key());
        width += section.spacing(previous, 0.) + minimum;
        previous = Some(section);
    }
    if more {
        width += Section::Settings.spacing(previous, 0.) + design::glyph_btn_w(cx);
    }
    width
}

/// Fold optional placements from the right, preserving both lists' relative order. While
/// scanning backwards the neighbour on the left is intact and the one on the right is known.
fn fold<'a>(entries: &mut Vec<Entry<'a>>, room: f32, gap: f32, more: f32) -> Vec<Entry<'a>> {
    let keep = required(entries);
    let mut width = occupied(entries, gap, Some(more));
    let mut right = Section::Settings;
    let mut cut = entries.len();
    for (index, entry) in entries.iter().enumerate().rev() {
        if keep.contains(&index) {
            right = entry.section;
            continue;
        }
        let left = index.checked_sub(1).map(|i| entries[i].section);
        width -= entry.width
            + entry.section.spacing(left, gap)
            + right.spacing(Some(entry.section), gap)
            - right.spacing(left, gap);
        cut = index;
        if width <= room {
            break;
        }
    }
    let mut tail = Vec::new();
    for (i, entry) in entries.split_off(cut).into_iter().enumerate() {
        if keep.contains(&(cut + i)) {
            entries.push(entry);
        } else {
            tail.push(entry);
        }
    }
    tail
}

/// Shed labels before folding controls. A whole control can free enough space to restore
/// several captions. Tighten gaps and shorten sizes only if the required controls alone overflow.
fn fit<'a>(entries: &mut Vec<Entry<'a>>, room: f32, cx: &App) -> (Vec<Entry<'a>>, f32) {
    let mut gap = design::ui_value(cx, design::CHROME_GAP);
    if occupied(entries, gap, None) <= room {
        return (Vec::new(), gap);
    }
    for entry in &mut *entries {
        entry.choose(0.);
    }
    let more = design::glyph_btn_w(cx);
    let tail = if occupied(entries, gap, None) > room {
        fold(entries, room, gap, more)
    } else {
        Vec::new()
    };
    let trigger = (!tail.is_empty()).then_some(more);
    if occupied(entries, gap, trigger) > room {
        let base = occupied(entries, 0., trigger);
        if base > room
            && let Some(entry) = entries.iter_mut().find(|e| e.sizes.is_some())
            && let Some(sizes) = &entry.sizes
        {
            entry.count = Some(sizes.shorten(&mut entry.face, room - base + entry.width));
            entry.width = entry.face.width;
            entry.form = 0;
        }
        let fixed = occupied(entries, 0., trigger);
        let gaps = occupied(entries, 1., trigger) - fixed;
        if gaps > 0. {
            gap = gap.min(((room - fixed) / gaps).max(0.));
        }
    }
    let mut spare = room - occupied(entries, gap, trigger);
    for entry in entries {
        let budget = entry.width + spare;
        entry.choose(budget);
        spare = budget - entry.width;
    }
    (tail, gap)
}

/// The selected form and any shortened version of it address the same placement.
fn host<'a>(item: &'a Item, faces: &'a Faces, window: &Window) -> ControlHost<'a> {
    ControlHost {
        window: window.window_handle(),
        group: &faces.group,
        row: &BarId::Trading,
        host: BarId::Trading.as_str(),
        place: item.place().as_str(),
        count: item.count(),
        tab: None,
    }
}

/// The overflow holds the actual controls, including editable fields and popover triggers.
/// A nested popup extends outside More. Keep it mounted during the gesture and finish
/// an inline sell edit when More itself is deliberately dismissed.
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
            .map(|entry| entry.item.place().clone())
            .collect();
        return div()
            .flex_none()
            .debug_selector(|| "trading-overflow".into())
            .child(editor.more(
                lite,
                "trading",
                ids,
                placements::more_button("trade-more", p, cx),
                window,
                cx,
            ))
            .into_any_element();
    }
    let reveal = tail
        .iter()
        .find_map(|entry| lite.pointing_at(entry.item.key()));
    let mut keys = Vec::with_capacity(tail.len());
    let gap = design::ui_value(cx, design::CHROME_GAP);
    let viewport = window.viewport_size();
    let inset = design::ui_value(cx, design::HEADER_PAD_X) * 2. + gap * 2.;
    let available = (f32::from(viewport.width) - inset).max(design::glyph_btn_w(cx));
    let height = (f32::from(viewport.height)
        - design::header_height(cx) * 2.
        - design::toolbar_height(cx)
        - inset)
        .max(design::toolbar_height(cx));
    let mut width = 0_f32;
    let mut items = Vec::with_capacity(tail.len());
    for mut entry in tail {
        keys.push(entry.face.anchor.key.clone());
        entry.choose(available);
        width += entry.width + gap;
        items.push(entry.mount(lite, cx));
    }
    let width = (width - gap).min(available);
    let body = h_flex()
        .id("trade-overflow-controls")
        .w(px(width))
        .max_h(px(height))
        .overflow_y_scroll()
        .items_center()
        .gap(px(gap))
        .flex_wrap()
        .children(items);
    let button = placements::more_button("trade-more", p, cx);
    let trigger = div()
        .flex_none()
        .debug_selector(|| "trading-overflow".into())
        .child(placements::overflow(
            "trade-overflow",
            button,
            body,
            Some(width),
            keys,
        ))
        .into_any_element();
    match reveal {
        Some(control) => lite.mark(control, trigger, cx),
        None => trigger,
    }
}

/// A reveal follows the current placement and highlights More when the face is folded.
/// Restore a missing control at its native position only for the duration of the reveal.
fn visible<'a>(lite: &'a LiteView, backend: &Backend, group: &str) -> Cow<'a, [Item]> {
    let items = lite.row(&BarId::Trading);
    let mut reveal = 0;
    for control in LiteControl::ALL {
        if control.section() == LiteSection::Toolbar
            && (lite.flashing(control) || lite.held(control))
            && !backend.bars(group).shows(control)
        {
            reveal |= control.bit();
        }
    }
    if reveal == 0 {
        return Cow::Borrowed(items);
    }
    let missing = |key: &str| LiteControl::from_key(key).is_some_and(|c| reveal & c.bit() != 0);
    let native = bars::derive(&missing, lite.size_buttons(), lite.sell_buttons());
    let mut row = items.to_vec();
    for item in native.row(&BarId::Trading).unwrap_or_default() {
        if missing(item.key()) {
            let at = if Section::of(item.key()).launcher() {
                row.len()
            } else {
                row.iter()
                    .rposition(|i| !Section::of(i.key()).launcher())
                    .map_or(0, |i| i + 1)
            };
            row.insert(at, item.clone());
        }
    }
    Cow::Owned(row)
}

/// Share one trading snapshot, fit visiting faces and separate only adjacent surviving groups.
pub(super) fn row(
    row: Stateful<Div>,
    faces: &Rc<Faces>,
    lite: &LiteView,
    width: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let phase_us = crate::diag::timer();
    let Some(backend) = faces.backend.upgrade() else {
        return row.into_any_element();
    };
    let shell = faces.shell.as_ref().and_then(WeakEntity::upgrade);
    let items = visible(lite, backend.read(cx), &faces.group);
    let mut entries = Vec::new();
    let visitors = placements::RowControls::for_rows(lite);
    for item in items.iter().filter(|item| item.shown()) {
        let host = host(item, faces, window);
        let sizes = if item.key() == controls::SIZES {
            let editing = shell
                .as_ref()
                .and_then(|s| s.read(cx).editing_size_at(item.place()));
            let id = SharedString::from(format!("size-origin:{}", host.key()));
            let start = strips::SizeFocus::origin(id, window, cx);
            faces.placed_sizes(&host, editing, start, cx)
        } else {
            None
        };
        let face = if controls::home(item.key()) == Some(BarId::Trading) {
            faces.draw(item.key(), &host, sizes.as_deref(), cx)
        } else {
            visitors.draw(item.key(), host, &backend, shell.as_ref(), faces.p, cx)
        };
        if let Some(face) = face {
            entries.push(Entry {
                item,
                section: Section::of(item.key()),
                count: item.count(),
                form: 0,
                width: face.width.ceil(),
                face,
                sizes,
            });
        }
    }
    let room = width - 2. * design::ui_value(cx, design::HEADER_PAD_X);
    let (tail, gap) = fit(&mut entries, room, cx);
    crate::diag::record_us(&crate::diag::TOOLBAR_FIT_US, phase_us);
    let phase_us = crate::diag::timer();
    #[cfg(test)]
    let counts = |key| {
        entries
            .iter()
            .filter(|e| e.item.key() == key)
            .filter_map(|e| e.count)
            .max()
            .unwrap_or_default()
    };
    #[cfg(test)]
    let slots = (counts(controls::SIZES), counts(controls::SELLS));
    let split = entries
        .iter()
        .rposition(|entry| !entry.section.launcher())
        .map_or(0, |i| i + 1);
    let more =
        (!tail.is_empty()).then(|| (Section::Settings, overflow(tail, lite, faces.p, window, cx)));
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut previous = None;
    let items = entries
        .into_iter()
        .map(|entry| (entry.section, entry.mount(lite, cx)))
        .chain(more);
    for (index, (section, child)) in items.enumerate() {
        let side = if index < split { &mut left } else { &mut right };
        if previous.is_some_and(|group| group != section) {
            side.push(design::chrome_divider(cx, faces.p).into_any_element());
        }
        side.push(child);
        previous = Some(section);
    }
    let row = row
        .gap(px(gap))
        .children(left)
        .when(!right.is_empty(), |row| {
            row.child(
                design::chrome_section(cx)
                    .gap(px(gap))
                    .ml_auto()
                    .children(right),
            )
        });
    crate::diag::record_us(&crate::diag::TOOLBAR_TRADE_US, phase_us);
    #[cfg(test)]
    let row = crate::chrome::tests::record::trading(row, Vec::new(), slots.0, slots.1);
    row.into_any_element()
}
