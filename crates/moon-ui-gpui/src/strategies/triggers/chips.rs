//! Key chips on the tree's rows while the "Triggers" tab is open.
//!
//! A strategy row carries what the strategy sets (⚑ signal, $ buy, + profit, − loss), starts on
//! (▸), is blacklisted by (⊘) and clears (✕), followed by «выкл», ⊘ «will not start» and ⚠. A
//! dashed chip is a key nobody on the core sets; a faded one is a key whose every line is dead.
//! A core row shows its key count, free numbers and remarks instead of its on/total counters.
//!
//! The chip data is computed in the tree build (cached on the tree signature, which folds in the
//! maps' revision); rendering only lays it out.

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_core::feed::trigger_keys::{
    CoreKeys, CoreSummary, IdleReason, IssueKind, MissReason, SetVia, is_news_key,
};
use moon_ui::{MoonPalette, h_flex};
use rust_i18n::t;

use crate::design;
use crate::design::{moon, moon_alpha};

/// How many chips a row draws before folding the rest into `+N`.
const ROW_CHIPS: usize = 4;

/// What a chip says the strategy does with the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChipRole {
    Set(SetVia),
    Start,
    Block { sell: bool },
    Clear,
}

/// One key chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Chip {
    pub(crate) role: ChipRole,
    pub(crate) key: u16,
    /// Nothing on the core sets the key (news keys excepted).
    pub(crate) orphan: bool,
    /// Every line of the key is dead.
    pub(crate) dead: bool,
}

/// A strategy row's chips and marks.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StrategyChips {
    /// The first [`ROW_CHIPS`] chips.
    pub(crate) chips: Vec<Chip>,
    /// Chips folded into `+N`.
    pub(crate) more: usize,
    pub(crate) off: bool,
    /// Why it never runs, when switched on and idle.
    pub(crate) idle: Option<IdleReason>,
    /// The remarks that concern it.
    pub(crate) issues: Vec<IssueKind>,
}

/// The chips of strategy `id`, or `None` when it touches no key and has nothing to report.
pub(crate) fn strategy_chips(map: &CoreKeys, id: u64) -> Option<StrategyChips> {
    let s = map.strategies.get(&id)?;
    // A strategy whose trigger fields are all broken touches no key and still has to show why:
    // a list error forbids it every entry.
    if !s.has_keys() && s.idle.is_none() && map.issues_of(id).next().is_none() {
        return None;
    }
    let orphan =
        |key: u16| !is_news_key(key) && map.keys.get(&key).is_none_or(|u| u.setters.is_empty());
    let mut all: Vec<Chip> = Vec::new();
    let mut push = |role: ChipRole, key: u16, can_orphan: bool| {
        all.push(Chip {
            role,
            key,
            orphan: can_orphan && orphan(key),
            dead: map.key_dead(key),
        })
    };
    for set in &s.sets {
        push(ChipRole::Set(set.via), set.key, false);
    }
    for st in &s.starts {
        push(ChipRole::Start, st.key, true);
    }
    for bl in &s.blocks {
        push(ChipRole::Block { sell: bl.sell }, bl.key, true);
    }
    for key in &s.clears {
        push(ChipRole::Clear, *key, false);
    }
    let more = all.len().saturating_sub(ROW_CHIPS);
    all.truncate(ROW_CHIPS);
    Some(StrategyChips {
        chips: all,
        more,
        off: !s.on,
        idle: s.idle.clone(),
        issues: map.issues_of(id).map(|i| i.kind.clone()).collect(),
    })
}

/// Why a switched-on strategy never runs, in words.
pub(crate) fn idle_text(why: &IdleReason, names: &dyn Fn(u64) -> String) -> String {
    match why {
        IdleReason::Blocked(field) => {
            t!("strat.trig_idle_blocked", field = field.field()).to_string()
        }
        IdleReason::Unfed { all_keys, misses } => {
            let parts: Vec<String> = misses
                .iter()
                .map(|(key, miss)| match miss {
                    MissReason::ZeroWindow => t!("strat.trig_miss_zero", key = key).to_string(),
                    MissReason::NoSetter => t!("strat.trig_miss_no_setter", key = key).to_string(),
                    MissReason::SettersIdle(ids) => t!(
                        "strat.trig_miss_setters_idle",
                        key = key,
                        names = ids
                            .iter()
                            .map(|id| names(*id))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                    .to_string(),
                })
                .collect();
            let head = match all_keys {
                true => t!("strat.trig_idle_all_keys").to_string(),
                false => t!("strat.trig_idle").to_string(),
            };
            format!("{head}: {}", parts.join("; "))
        }
    }
}

/// The glyph a chip opens with.
pub(crate) fn glyph(role: ChipRole) -> &'static str {
    match role {
        ChipRole::Set(SetVia::Signal) => "⚑",
        ChipRole::Set(SetVia::Buy) => "$",
        ChipRole::Set(SetVia::Profit) => "+",
        ChipRole::Set(SetVia::Loss) => "−",
        ChipRole::Start => "▸",
        ChipRole::Block { .. } => "⊘",
        ChipRole::Clear => "✕",
    }
}

/// The colour of a role: amber sets, green starts, red blacklists, blue clears.
pub(crate) fn role_color(role: ChipRole, p: &MoonPalette) -> u32 {
    match role {
        ChipRole::Set(_) => p.amber,
        ChipRole::Start => p.green,
        ChipRole::Block { .. } => p.red,
        ChipRole::Clear => p.blue,
    }
}

/// A chip's tooltip.
fn chip_tip(chip: &Chip) -> String {
    let what = match chip.role {
        ChipRole::Set(via) => t!(set_key(via), key = chip.key).to_string(),
        ChipRole::Start => t!("strat.trig_chip_start", key = chip.key).to_string(),
        ChipRole::Block { sell: false } => t!("strat.trig_chip_block", key = chip.key).to_string(),
        ChipRole::Block { sell: true } => {
            t!("strat.trig_chip_block_sell", key = chip.key).to_string()
        }
        ChipRole::Clear => t!("strat.trig_chip_clear", key = chip.key).to_string(),
    };
    let mut tip = what;
    if chip.orphan {
        tip.push_str(" · ");
        tip.push_str(&t!("strat.trig_chip_orphan"));
    }
    if chip.dead {
        tip.push_str(" · ");
        tip.push_str(&t!("strat.trig_chip_dead"));
    }
    tip
}

/// Locale key of a setter chip's tooltip.
fn set_key(via: SetVia) -> &'static str {
    match via {
        SetVia::Signal => "strat.trig_chip_set_signal",
        SetVia::Buy => "strat.trig_chip_set_buy",
        SetVia::Profit => "strat.trig_chip_set_profit",
        SetVia::Loss => "strat.trig_chip_set_loss",
    }
}

/// One small bordered key label.
pub(crate) fn key_label(
    id: SharedString,
    text: String,
    color: u32,
    orphan: bool,
    dead: bool,
    step: f32,
    app: &App,
) -> Stateful<Div> {
    let p = MoonPalette::active(app);
    let color = if orphan { p.text_muted } else { color };
    div()
        .id(id)
        .flex_none()
        .px(design::ui_px(app, 3.0))
        .rounded(design::ui_px(app, 2.0))
        .border_1()
        .border_color(if orphan {
            moon(p.border)
        } else {
            moon_alpha(color, 0.5)
        })
        .when(orphan, |d| d.border_dashed())
        .bg(moon(p.surface))
        .text_color(moon(color))
        .font_family(design::mono())
        .text_size(design::t_body_step_px(app, step - 2.0))
        .line_height(design::ui_px(app, 14.0 + step))
        .when(dead, |d| d.opacity(0.4))
        .child(text)
}

/// The chips and marks of a strategy row.
pub(crate) fn render_chips(
    view: &Entity<crate::strategies::StrategiesView>,
    core: moon_core::session::CoreId,
    row: &str,
    chips: &StrategyChips,
    step: f32,
    app: &App,
) -> AnyElement {
    let p = MoonPalette::active(app);
    let mark = |id: &str, text: String, color: u32| {
        div()
            .id(SharedString::from(format!("{row}-{id}")))
            .flex_none()
            .text_color(moon(color))
            .text_size(design::t_body_step_px(app, step - 2.0))
            .child(text)
    };
    // Tooltip text is resolved when it opens: it names strategies, and the row renders on every
    // repaint.
    let names_tip = |make: Box<dyn Fn(&dyn Fn(u64) -> String) -> String>| {
        let view = view.clone();
        move |window: &mut Window, app: &mut App| {
            let text = {
                let store = view.read(app).backend.read(app).session.store();
                let rows = store
                    .core(core)
                    .map(|cd| cd.strategies.as_slice())
                    .unwrap_or(&[]);
                let names = |id: u64| {
                    rows.iter()
                        .find(|r| r.id == id)
                        .map_or_else(|| id.to_string(), |r| r.name.clone())
                };
                make(&names)
            };
            crate::panels::common::text_tooltip(text)(window, app)
        }
    };
    // The key chips give way when the row is narrow; the marks after them never do, because they
    // are the part that says something is wrong.
    let keys = h_flex()
        .flex_shrink(1.0)
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .gap(design::ui_px(app, 3.0))
        .children(chips.chips.iter().enumerate().map(|(i, chip)| {
            key_label(
                SharedString::from(format!("{row}-chip-{i}")),
                format!("{}{}", glyph(chip.role), chip.key),
                role_color(chip.role, &p),
                chip.orphan,
                chip.dead,
                step,
                app,
            )
            .tooltip(crate::panels::common::text_tooltip(chip_tip(chip)))
        }))
        .when(chips.more > 0, |r| {
            r.child(key_label(
                SharedString::from(format!("{row}-chip-more")),
                format!("+{}", chips.more),
                p.text_muted,
                false,
                false,
                step,
                app,
            ))
        });
    let marks = h_flex()
        .flex_none()
        .items_center()
        .gap(design::ui_px(app, 3.0))
        .when(chips.off, |r| {
            r.child(mark("off", t!("strat.trig_off").to_string(), p.text_muted))
        })
        .when_some(chips.idle.clone(), |r, why| {
            r.child(
                mark("idle", "⊘".to_string(), p.amber)
                    .tooltip(names_tip(Box::new(move |names| idle_text(&why, names)))),
            )
        })
        .when(!chips.issues.is_empty(), |r| {
            let issues = chips.issues.clone();
            r.child(
                mark("issue", "⚠".to_string(), p.amber).tooltip(names_tip(Box::new(move |_| {
                    issues
                        .iter()
                        .map(super::popup::issue_text)
                        .collect::<Vec<_>>()
                        .join("\n")
                }))),
            )
        });
    h_flex()
        .flex_shrink(1.0)
        .min_w_0()
        .items_center()
        .gap(design::ui_px(app, 3.0))
        .child(keys)
        .child(marks)
        .into_any_element()
}

/// A core row's summary in place of its on/total counters: «кл. N · своб. M · ⚠K · ⊘L · X выкл».
pub(crate) fn core_summary(row: &str, sum: CoreSummary, step: f32, app: &App) -> AnyElement {
    let p = MoonPalette::active(app);
    let size = design::t_body_step_px(app, step - 1.0);
    let part = |text: String, color: u32| div().flex_none().text_color(moon(color)).child(text);
    let tip = t!(
        "strat.trig_core_tip",
        keys = sum.keys,
        free = sum.free,
        off = sum.off,
        idle = sum.idle,
        issues = sum.issues
    )
    .to_string();
    if sum.strategies == 0 {
        let text = t!("strat.trig_core_none").to_string();
        return div()
            .id(SharedString::from(format!("{row}-trig-sum")))
            .flex_1()
            .min_w_0()
            .truncate()
            .tooltip(crate::panels::common::text_tooltip(text.clone()))
            .text_size(size)
            .text_color(moon(p.text_muted))
            .child(text)
            .into_any_element();
    }
    let sep = || part("·".to_string(), p.text_faint);
    h_flex()
        .id(SharedString::from(format!("{row}-trig-sum")))
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .gap(design::ui_px(app, 4.0))
        .text_size(size)
        .font_family(design::mono())
        .child(part(
            t!("strat.trig_core_keys", n = sum.keys).to_string(),
            p.text_muted,
        ))
        .child(sep())
        .child(part(
            t!("strat.trig_core_free", n = sum.free).to_string(),
            p.text_muted,
        ))
        .when(sum.issues > 0, |r| {
            r.child(sep())
                .child(part(format!("⚠{}", sum.issues), p.amber))
        })
        .when(sum.idle > 0, |r| {
            r.child(sep())
                .child(part(format!("⊘{}", sum.idle), p.amber))
        })
        .when(sum.off > 0, |r| {
            r.child(sep()).child(part(
                t!("strat.trig_core_off", n = sum.off).to_string(),
                p.text_muted,
            ))
        })
        .tooltip(crate::panels::common::text_tooltip(tip))
        .into_any_element()
}
