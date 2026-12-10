//! Shared counter columns, localized count labels and heading indicators.

use super::*;

/// What a core row's orders slot draws when the core has no open order: a dash, so an empty slot
/// cannot be mistaken for a count that failed to arrive.
pub(super) const ORDERS_NONE: &str = "—";

/// A count cell can be blank, unknown, or carry a measured value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum CountValue {
    #[default]
    Blank,
    Dash,
    Number(usize),
}

impl CountValue {
    /// Spell a single cell without punctuation from its neighbours.
    fn text(self) -> String {
        match self {
            Self::Blank => String::new(),
            Self::Dash => ORDERS_NONE.to_string(),
            Self::Number(n) => n.to_string(),
        }
    }

    /// Keep a missing running state distinct from a confirmed zero.
    fn running(active: Option<usize>) -> Self {
        active.map_or(Self::Dash, Self::Number)
    }

    /// Distinguish the zero-orders dash from a row that owns no orders column.
    fn orders(open_orders: Option<usize>) -> Self {
        match open_orders {
            None => Self::Blank,
            Some(0) => Self::Dash,
            Some(n) => Self::Number(n),
        }
    }
}

/// Numeric content and explanation for one heading's trailing columns.
pub(super) struct RowCounts {
    pub(super) on: CountValue,
    pub(super) total: Option<usize>,
    pub(super) orders: CountValue,
    /// Localized explanation of the counters shown by this heading.
    pub(super) tip: SharedString,
}

impl RowCounts {
    /// Counters for a core or folder heading, whose numbers cover its whole subtree.
    ///
    /// Folders share the running and total columns without an order count. A stopped engine
    /// supplies a confirmed zero, and an unknown engine can leave the running count unreported.
    pub(super) fn subtree(
        active: Option<usize>,
        total: usize,
        open_orders: Option<usize>,
        engine: Option<bool>,
    ) -> Self {
        let counts_tip = match (active, engine) {
            (_, Some(false)) => rust_i18n::t!("strat.tree_counts_tip_stopped").to_string(),
            (Some(_), _) => rust_i18n::t!("strat.tree_counts_tip_running").to_string(),
            _ => rust_i18n::t!("strat.tree_counts_tip").to_string(),
        };
        Self {
            on: CountValue::running(active),
            total: Some(total),
            orders: CountValue::orders(open_orders),
            tip: SharedString::from(if open_orders.is_some_and(|n| n > 0) {
                format!(
                    "{counts_tip} · {}",
                    rust_i18n::t!("strat.tree_open_orders_tip")
                )
            } else {
                counts_tip
            }),
        }
    }

    /// Counters for a folder holding nothing: no numbers, and a tooltip that says why.
    ///
    /// Shared column widths still reserve the same space beside the caption.
    pub(super) fn empty_folder(tip: Option<String>) -> Self {
        Self {
            on: CountValue::Blank,
            total: None,
            orders: CountValue::Blank,
            tip: SharedString::from(tip.unwrap_or_default()),
        }
    }

    /// Counters for a core's Deleted heading, which carries one number and no orders.
    pub(super) fn deleted(count: usize) -> Self {
        let mut counts = Self::single(count);
        counts.tip = rust_i18n::t!("strat.tree_deleted_count_tip")
            .to_string()
            .into();
        counts
    }

    /// A section or collection that puts its only count in the running-count column.
    pub(super) fn single(count: usize) -> Self {
        Self {
            on: CountValue::Number(count),
            total: None,
            orders: CountValue::Blank,
            tip: SharedString::default(),
        }
    }
}

/// A localized word and its measured space on either side.
#[derive(Default)]
struct LabelCell {
    text: SharedString,
    width: Pixels,
    left: Pixels,
    right: Pixels,
}

impl LabelCell {
    /// Reserve no spacing for an absent part, including an empty prefix or suffix.
    fn measure(text: &str, left: Pixels, right: Pixels, width: impl Fn(&str) -> Pixels) -> Self {
        if text.is_empty() {
            return Self::default();
        }
        Self {
            text: text.to_owned().into(),
            width: width(text) + left + right,
            left,
            right,
        }
    }
}

/// Measured, locale-specific heading widths shared by the virtual list.
pub(crate) struct HeadingColumns {
    on: Pixels,
    total: Pixels,
    orders: Pixels,
    pre: LabelCell,
    mid: LabelCell,
    post: LabelCell,
    unit: LabelCell,
    slash: LabelCell,
    pill: Pixels,
}

impl HeadingColumns {
    /// Measure core values and single counts independently of which children are expanded.
    pub(super) fn measure(
        nodes: impl Iterator<Item = (Option<usize>, usize, usize)>,
        single_counts: impl Iterator<Item = usize>,
        step: f32,
        window: &Window,
        app: &App,
    ) -> Self {
        let width = |text: &str| shaped_width(text, step, FontWeight::NORMAL, true, window, app);
        let none = px(0.0);
        let space = width(" ") / 2.0;
        let mid = rust_i18n::t!("strat.tree_counts_mid");
        let mid_space = if mid == "/" { none } else { space };
        let dash = width(ORDERS_NONE);
        let mut columns = Self {
            on: dash,
            total: none,
            orders: dash,
            pre: LabelCell::measure(&rust_i18n::t!("strat.tree_counts_pre"), none, space, width),
            mid: LabelCell::measure(&mid, mid_space, mid_space, width),
            post: LabelCell::measure(&rust_i18n::t!("strat.tree_counts_post"), space, none, width),
            unit: LabelCell::measure(&rust_i18n::t!("strat.tree_orders_unit"), space, none, width),
            slash: LabelCell::measure("/", none, none, width),
            pill: [EnginePill::Running, EnginePill::Stopped]
                .into_iter()
                .map(|pill| {
                    shaped_width(
                        &pill.label(),
                        step + PILL_TEXT_STEP,
                        PILL_WEIGHT,
                        false,
                        window,
                        app,
                    )
                })
                .reduce(Pixels::max)
                .unwrap_or_default()
                + design::ui_px(app, PILL_PAD_X * 2.0 + PILL_DOT + PILL_GAP),
        };
        let number_width = |n: usize| width(&n.to_string());
        for (on, total, orders) in nodes {
            if let Some(on) = on {
                columns.on = columns.on.max(number_width(on));
            }
            columns.total = columns.total.max(number_width(total));
            columns.orders = columns.orders.max(number_width(orders));
        }
        for count in single_counts {
            columns.on = columns.on.max(number_width(count));
        }
        columns
    }

    /// Render both counter groups with their shared widths. Absent values reserve their cells.
    pub(super) fn render(&self, counts: &RowCounts, compact: bool, step: f32, app: &App) -> Div {
        let p = MoonPalette::active(app);
        let primary = CounterText {
            color: if counts.total == Some(0) && counts.orders != CountValue::Blank {
                p.text_faint
            } else {
                p.text_muted
            },
            step,
        };
        let orders = CounterText {
            color: p.text_soft,
            step,
        };
        let empty = LabelCell::default();
        let (pre, mid, post, unit) = if compact {
            (&empty, &self.slash, &empty, &empty)
        } else {
            (&self.pre, &self.mid, &self.post, &self.unit)
        };
        let gap = if compact {
            COMPACT_COUNTS_GAP
        } else {
            COUNTS_GAP
        };
        let fraction = counts.total.is_some();
        h_flex()
            .flex_none()
            .items_center()
            .child(primary.label("heading-pre", pre, fraction, false, app))
            .child(primary.number("heading-on", counts.on, self.on, true, app))
            .child(primary.label("heading-mid", mid, fraction, true, app))
            .child(primary.number(
                "heading-total",
                counts.total.map_or(CountValue::Blank, CountValue::Number),
                self.total,
                false,
                app,
            ))
            .child(primary.label("heading-post", post, fraction, false, app))
            .child(div().flex_none().w(design::ui_px(app, gap)))
            .child(orders.number("heading-orders", counts.orders, self.orders, true, app))
            .child(orders.label(
                "heading-orders-unit",
                unit,
                matches!(counts.orders, CountValue::Number(_)),
                false,
                app,
            ))
    }
}

/// Shape at the painted font and round up as GPUI does when laying out text elements.
fn shaped_width(
    text: &str,
    step: f32,
    weight: FontWeight,
    mono: bool,
    window: &Window,
    app: &App,
) -> Pixels {
    let runs = [TextRun {
        len: text.len(),
        font: Font {
            weight,
            ..font(MoonTheme::active_tokens(app).font_family(mono))
        },
        ..TextRun::default()
    }];
    window
        .text_system()
        .shape_line(
            text.to_owned().into(),
            design::t_body_step_px(app, step),
            &runs,
            None,
        )
        .width
        .ceil()
}

/// Font and tone shared within one of the two counter groups.
struct CounterText {
    color: u32,
    step: f32,
}

impl CounterText {
    /// Render one number at the chosen edge of its fixed-width column.
    fn number(
        &self,
        selector: &'static str,
        value: CountValue,
        width: Pixels,
        right: bool,
        app: &App,
    ) -> Div {
        h_flex()
            .debug_selector(|| selector.into())
            .flex_none()
            .w(width)
            .when(right, |cell| cell.justify_end())
            .when(value != CountValue::Blank, |cell| {
                cell.child(
                    self.text(value.text().into(), app)
                        .debug_selector(|| format!("{selector}-text")),
                )
            })
    }

    /// Draw an optional localized word in its padded column.
    fn label(
        &self,
        selector: &'static str,
        label: &LabelCell,
        show: bool,
        center: bool,
        app: &App,
    ) -> Div {
        h_flex()
            .debug_selector(|| selector.into())
            .flex_none()
            .w(label.width)
            .pl(label.left)
            .pr(label.right)
            .when(center, |cell| cell.justify_center())
            .when(show && !label.text.is_empty(), |cell| {
                cell.child(
                    self.text(label.text.clone(), app)
                        .debug_selector(|| format!("{selector}-text")),
                )
            })
    }

    /// Keep every counter cell at the row's one monospaced text size.
    fn text(&self, text: SharedString, app: &App) -> Div {
        div().flex_none().child(
            MoonText::new(text)
                .mono(true)
                .uppercase(false)
                .color(self.color)
                .rendered_metrics(design::text_metrics(
                    app,
                    self.step,
                    ROW_LINE_BASE + self.step,
                ))
                .render(),
        )
    }
}

/// The status pill a core row opens with, decided from the engine state the tree already reads.
///
/// Row activity is reported separately and can change while this pill stays green.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EnginePill {
    /// The core confirmed its strategy engine runs: green "running".
    Running,
    /// The core reported its strategy engine stopped: amber "stop".
    Stopped,
    /// Nothing confirmed on this connection: a neutral pill with no claim in it.
    Unknown,
}

impl EnginePill {
    /// Map the confirmed engine state to its pill.
    ///
    /// Args:
    ///     engine: `Some(true)` running, `Some(false)` stopped, `None` unconfirmed.
    ///
    /// Returns:
    ///     The pill to draw.
    pub(crate) fn from_engine(engine: Option<bool>) -> Self {
        match engine {
            Some(true) => Self::Running,
            Some(false) => Self::Stopped,
            None => Self::Unknown,
        }
    }

    /// The pill's localized word, empty for [`Self::Unknown`], which draws only its dot.
    pub(crate) fn label(self) -> String {
        match self {
            Self::Running => rust_i18n::t!("strat.tree_engine_running_tag").to_string(),
            Self::Stopped => rust_i18n::t!("strat.tree_engine_stopped_tag").to_string(),
            Self::Unknown => String::new(),
        }
    }
}

/// Render a core row's status pill: a dot plus the engine word on a tinted ground.
///
/// The longest word in the current locale sets the width of every worded pill.
///
/// Args:
///     pill: State to draw.
///     columns: Shared widths measured for the active locale and typography.
///     compact: Whether the tree is narrow enough to draw the dot alone; the word then lives
///         in the counters' tooltip.
///     step: Local unscaled text-size step, so the pill rides the row's own text size.
///     app: Application context used for palette and scaled geometry.
///
/// Returns:
///     A `flex_none` pill element.
pub(super) fn engine_pill(
    pill: EnginePill,
    columns: &HeadingColumns,
    compact: bool,
    step: f32,
    app: &App,
) -> AnyElement {
    let p = MoonPalette::active(app);
    let (fg, bg) = match pill {
        EnginePill::Running => (p.green, moon_alpha(p.green, 0.16)),
        EnginePill::Stopped => (p.amber, moon_alpha(p.amber, 0.18)),
        EnginePill::Unknown => (p.text_muted, moon_alpha(p.text_muted, 0.12)),
    };
    let dot = design::ui_px(app, PILL_DOT);
    let padding = if compact {
        COMPACT_PILL_PAD_X
    } else {
        PILL_PAD_X
    };
    h_flex()
        .flex_none()
        .when(!compact, |pill| pill.min_w(columns.pill))
        .h(design::ui_px(app, ROW_LINE_BASE + step + 2.0))
        .px(design::ui_px(app, padding))
        .gap(design::ui_px(app, PILL_GAP))
        .items_center()
        .rounded(design::ui_px(app, 8.0))
        .bg(bg)
        .child(div().flex_none().size(dot).rounded_full().bg(rgb(fg)))
        .when(!compact && pill != EnginePill::Unknown, |el| {
            el.child(
                MoonText::new(pill.label())
                    .mono(false)
                    .uppercase(false)
                    .color(fg)
                    .weight(PILL_WEIGHT.0)
                    .rendered_metrics(design::text_metrics(
                        app,
                        step + PILL_TEXT_STEP,
                        ROW_LINE_BASE + step,
                    ))
                    .render(),
            )
        })
        .into_any_element()
}

/// What a folder row has inside it, which decides how much of a row it draws.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FolderFill {
    /// Holds at least one strategy, filtered away or not.
    Populated,
    /// Holds nothing, and the CORE says so — it keeps this folder in its own tree.
    EmptyOnCore,
    /// Holds nothing and exists only in this window: either the core cannot keep empty folders, or
    /// it has not confirmed this one yet.
    EmptyLocal,
}

impl FolderFill {
    /// Whether this row has anything to expand or to check.
    ///
    /// Both controls are omitted when it does not, because both would otherwise be live controls
    /// that cannot do anything: a caret that opens onto nothing, and a box whose "check every
    /// strategy below" covers no strategy. Their space is still reserved, so the caption of an
    /// empty folder stays on the same column as its siblings'.
    pub(super) fn has_contents(self) -> bool {
        matches!(self, Self::Populated)
    }

    /// The tooltip an empty folder's counter carries, or `None` for a populated one.
    pub(super) fn empty_tip(self) -> Option<String> {
        match self {
            Self::Populated => None,
            Self::EmptyOnCore => Some(rust_i18n::t!("strat.folder_empty_tip").to_string()),
            Self::EmptyLocal => Some(rust_i18n::t!("strat.folder_empty_local_tip").to_string()),
        }
    }
}

pub(super) enum ToggleTarget {
    Core(CoreId),
    Folder(CoreId, Vec<String>),
    /// The core's Deleted folder.
    Deleted(CoreId),
}

/// Resolve the heading's bundled MoonUI icon and passive caret pose.
///
/// Empty folders keep their identity even if retained expansion state says open, but never
/// advertise children. Core and Deleted headings retain their existing disclosure-only chrome.
pub(super) fn heading_chrome(
    target: &ToggleTarget,
    fill: FolderFill,
    expanded: bool,
) -> (Option<&'static str>, Option<bool>) {
    let caret = fill.has_contents().then_some(expanded);
    let icon = matches!(target, ToggleTarget::Folder(..)).then_some(match caret {
        Some(true) => "icons/folder-open.svg",
        _ => "icons/folder-closed.svg",
    });
    (icon, caret)
}

impl ToggleTarget {
    /// Return the core and folder segments this row acts on, or `None` for Deleted.
    ///
    /// One place deciding what a row addresses, so the context menu and the bulk checkbox cannot
    /// disagree about which rows carry a folder identity at all.
    pub(super) fn folder_key(&self) -> Option<(CoreId, Vec<String>)> {
        match self {
            Self::Core(core) => Some((*core, Vec::new())),
            Self::Folder(core, path) => Some((*core, path.clone())),
            Self::Deleted(_) => None,
        }
    }
}
