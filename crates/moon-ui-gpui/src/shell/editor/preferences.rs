//! Read-only projections shared by the scene and the inspector.

mod tables;
pub(super) use tables::Tables;

use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

use moon_core::config::{
    DetectViewCfg,
    presets::{
        SectionCodec,
        edit::Draft,
        ids::BlockKind,
        library::LibraryId,
        sections::{
            bars::{self, EffectiveRows},
            chart_view::{ChartViews, KindView},
            columns::ColumnsSection,
            lite::LiteSectionPayload,
        },
    },
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::Editor;
use crate::{
    Backend, backend::bars::BarLayout, chrome::lite::LiteView,
    persistence::chart_persist::ChartTabSpec,
};

/// Keep the original value alongside its projection. Undo and Reset may change just one section.
#[derive(Default)]
struct Section<T> {
    source: Option<Value>,
    value: T,
}

impl<T> Section<T> {
    /// An absent section and a removed section both fall back to the host's defaults.
    fn refresh(&mut self, draft: &Draft, key: &str, read: impl FnOnce(Option<&Value>) -> T) {
        let source = draft.section(key);
        if self.source.as_ref() != source {
            self.value = read(source);
            self.source = source.cloned();
        }
    }
}

/// Resolve the same visibility choices for the live preview and a save between renders.
pub(super) fn draft_lite(
    draft: &Draft,
    layout: &moon_core::config::WindowLayout,
    group: &str,
) -> LiteView {
    let key = bars::for_mode(draft.preset().mode).key();
    stored(key, draft.section(key), draft)
        .or_else(|| inherited(draft.section("lite")))
        .unwrap_or_else(|| LiteView::for_group(layout, group))
}

/// A derive marker deliberately returns to the captured visibility policy.
fn stored(key: &str, raw: Option<&Value>, draft: &Draft) -> Option<LiteView> {
    let mut rows = decode(raw.filter(|v| !bars::is_marker(key, v)))?;
    draft.filter_buttons(&mut rows);
    Some(LiteView::from_rows(Rc::new(BarLayout::new(
        EffectiveRows { rows, stored: true },
        0,
    ))))
}

/// Decode a legacy choice without publishing a change to the live layout.
fn inherited(raw: Option<&Value>) -> Option<LiteView> {
    let settings: LiteSectionPayload = decode(raw)?;
    Some(LiteView::from_rows(Rc::new(BarLayout::inherited(
        Some(&settings.cfg),
        0,
    ))))
}

/// An absent section follows the group's live card settings in both editor surfaces.
pub(super) fn detects(b: &Backend, group: &str, stored: Option<DetectViewCfg>) -> DetectViewCfg {
    stored.unwrap_or_else(|| b.detects_view.group(group))
}

/// The legacy section belongs to the original strip only until it has an entry of its own.
pub(super) fn inherits_chart_section(draft: &Draft, name: &str) -> bool {
    name == BlockKind::Chart.panel_name() && !draft.view().blocks.entries.contains_key(name)
}

/// A duplicated comparison has a reserved address but still displays its source set until Done.
pub(super) fn comparison_source(draft: &Draft, number: u32) -> Option<u32> {
    draft
        .copy_sets()
        .iter()
        .find(|(_, to)| *to == number)
        .map(|(from, _)| *from)
}

/// Only one inspector is visible. Its display snapshot never supplies a subsequent write.
struct DisplayedChart {
    name: String,
    tab: String,
    defaults: u64,
    spec: Option<Box<ChartTabSpec>>,
    view: Rc<KindView>,
}

/// A tab-only apply can replace any inherited field without changing the defaults revision.
/// Borrow the large label settings on cache hits and ignore geometry and price updates.
fn presentation(spec: &ChartTabSpec) -> impl PartialEq + '_ {
    (
        crate::chart_tabs::apply_all::spec_kind(spec),
        &spec.candle_view,
        &spec.chart_graphics,
        &spec.chart_labels,
        spec.orderbook_enabled,
        spec.show_zone,
    )
}

/// The callbacks share immutable decoded settings until the next real section change.
#[derive(Default)]
pub(super) struct Preferences {
    lite: Section<Option<LiteView>>,
    rows: Section<Option<LiteView>>,
    removed: BTreeSet<LibraryId>,
    columns: Section<ColumnsSection>,
    charts: Section<Rc<ChartViews>>,
    displayed: RefCell<Option<DisplayedChart>>,
    detects: Section<Option<DetectViewCfg>>,
}

/// Decode the borrowed payload only when the corresponding JSON has changed.
fn decode<T: DeserializeOwned>(value: Option<&Value>) -> Option<T> {
    let value = value?;
    #[cfg(test)]
    super::tests::DECODE.with(|n| n.set(n.get() + 1));
    T::deserialize(value).ok()
}

impl Preferences {
    /// A draft change may replace the active tab without changing the legacy chart section.
    pub fn refresh(&mut self, editor: &Editor, cx: &gpui::App) {
        *self.displayed.get_mut() = None;
        let draft = &editor.record.draft;
        self.lite.refresh(draft, "lite", inherited);
        if self.lite.value.is_none() {
            self.lite.value = Some(LiteView::for_group(
                &editor.backend.read(cx).layout,
                &editor.group,
            ));
        }
        let key = bars::for_mode(editor.mode).key();
        // A peer deletion changes which links resolve without changing this draft's raw history.
        if &self.removed != draft.removed_definitions() {
            self.removed.clone_from(draft.removed_definitions());
            self.rows.source = None;
            self.rows.value = None;
        }
        self.rows.refresh(draft, key, |raw| stored(key, raw, draft));
        self.columns
            .refresh(draft, "columns", |raw| decode(raw).unwrap_or_default());
        self.charts.refresh(draft, "chart_view", |raw| {
            Rc::new(decode(raw).unwrap_or_default())
        });
        self.detects.refresh(draft, "detects", decode);
    }

    /// The shell adds transient highlights to a separate copy.
    pub fn lite(&self) -> Option<LiteView> {
        self.rows.value.clone().or_else(|| self.lite.value.clone())
    }

    /// Read the edited preset's legacy table choices.
    pub fn columns(&self) -> &ColumnsSection {
        &self.columns.value
    }

    /// Share the view across the controls of a single chart form.
    pub fn charts(&self) -> Rc<ChartViews> {
        self.charts.value.clone()
    }

    /// Reuse the resolved view while the draft, defaults and matching record stay unchanged.
    pub fn chart_display(
        &self,
        name: &str,
        tab: &str,
        defaults: u64,
        spec: Option<&ChartTabSpec>,
        resolve: impl FnOnce() -> KindView,
    ) -> Rc<KindView> {
        let mut cached = self.displayed.borrow_mut();
        if let Some(record) = cached.as_ref()
            && record.name == name
            && record.tab == tab
            && record.defaults == defaults
            && record.spec.as_deref().map(presentation) == spec.map(presentation)
        {
            return record.view.clone();
        }
        let view = Rc::new(resolve());
        *cached = Some(DisplayedChart {
            name: name.into(),
            tab: tab.into(),
            defaults,
            spec: spec.cloned().map(Box::new),
            view: view.clone(),
        });
        view
    }

    /// Keep a full inherited detect configuration for the first one-field edit.
    pub fn detects(&self, b: &Backend, group: &str) -> Rc<DetectViewCfg> {
        Rc::new(detects(b, group, self.detects.value))
    }
}
