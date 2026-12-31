//! Read-only action descriptions shared by button placements and their editor.

use moon_core::config::presets::actions::{ButtonAction, WindowAction};
use moon_core::config::{HotkeysConfig, KeySlot};
use moon_core::session::CoreId;
use rust_i18n::t;

use crate::Backend;
use crate::hotkeys::{self, HotkeyAction};

/// The subject a button must identify, independent of the window where it is placed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Reach {
    /// Trading operations name both the coin and its core.
    Coin,
    /// Chart navigation, scale and image actions require a chart but name no coin.
    Chart,
    Core,
    Group,
    AllCores,
    Terminal,
}

/// Only actions with an observable state have a pressed face.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Toggle {
    Panic,
    Size(usize),
    Sell(usize),
    SellsToRect,
    Drawing,
}

impl Toggle {
    /// Read the same owner the key edits. An unresolved target has no known state.
    pub(crate) fn pressed(
        self,
        b: &Backend,
        group: &str,
        market: Option<(CoreId, &str)>,
    ) -> Option<bool> {
        Some(match self {
            Self::Panic => {
                let (core, coin) = market?;
                b.is_panic_armed(core, coin)
            }
            Self::Size(_) | Self::Sell(_) if b.is_auto_overview_scope(group) => return None,
            Self::Size(i) => b.write_aligned_order_sizes(group).1 == i,
            Self::Sell(i) => {
                let manual = b
                    .active_trade_core(group)
                    .is_some_and(|id| b.manual().strategy_owns_sell(id));
                !manual && b.write_aligned_group_exit(group).fixed_sell_slot == Some(i + 1)
            }
            Self::SellsToRect => b.sells_zone_armed(),
            // With a visible picker this button cycles, so it has no pressed state. Nor does it
            // while a tool stands over the drawing one: the press then takes a figure tool.
            Self::Drawing => {
                b.fig_draw_mode
                    && !b.sells_zone_armed()
                    && !b.cut_armed()
                    && b.figure_picker_hidden(group)
            }
        })
    }
}

/// A resolved command is data only. The toolbar remains the owner of window launches.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Route {
    Key(HotkeyAction),
    Window {
        window: WindowAction,
        owner: Option<String>,
    },
}

/// Read once for the button, its tooltip, the overflow menu and the library.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Description {
    pub name: String,
    pub reach: Reach,
    pub toggle: Option<Toggle>,
    pub route: Route,
}

impl Description {
    /// Settings previews affect the actual command, its chooser and the default caption.
    pub(crate) fn effective(action: ButtonAction, group: &str, b: &Backend) -> Option<Self> {
        Self::read(
            action,
            group,
            &b.preview.as_ref().unwrap_or(&b.config).hotkeys,
        )
    }

    /// The split count and the window owner are resolved here, never persisted in the library.
    fn read(action: ButtonAction, group: &str, keys: &HotkeysConfig) -> Option<Self> {
        if !action.offered() {
            return None;
        }
        Some(match action {
            ButtonAction::Key(slot) => {
                let resolved = hotkeys::action_of(slot, keys);
                let (reach, toggle) = classify(resolved)?;
                Self {
                    name: key_caption(slot, resolved),
                    reach,
                    toggle,
                    route: Route::Key(resolved),
                }
            }
            ButtonAction::Window(window) => {
                let (name, owner) = crate::controls::toolbar::launcher_details(window, group);
                Self {
                    name,
                    reach: if owner.is_some() {
                        Reach::Group
                    } else {
                        Reach::Terminal
                    },
                    toggle: None,
                    route: Route::Window { window, owner },
                }
            }
        })
    }

    /// Only market, account and order-setting actions need a trading disclosure.
    pub(crate) fn trading(&self) -> bool {
        match self.reach {
            Reach::Coin | Reach::Core | Reach::AllCores => true,
            Reach::Group => matches!(self.toggle, Some(Toggle::Size(_) | Toggle::Sell(_))),
            Reach::Chart | Reach::Terminal => false,
        }
    }

    /// The face and tooltip always name the next command, including an armed Panic.
    pub(crate) fn command_name(&self, pressed: bool) -> String {
        if pressed && self.toggle == Some(Toggle::Panic) {
            t!("chart_labels.act.stop_panic").to_string()
        } else {
            self.name.clone()
        }
    }
}

/// Slot labels keep the short B/S names from the control row and the two split
/// commands keep their separate identities even when their counts match.
fn key_caption(slot: KeySlot, resolved: HotkeyAction) -> String {
    match (slot, resolved) {
        (KeySlot::OrderSize(i), _) => t!("own_button.order_size", n = i + 1).to_string(),
        (KeySlot::SellPreset(i), _) => t!("own_button.sell_preset", n = i + 1).to_string(),
        (KeySlot::SplitOrder, HotkeyAction::SplitOrder { parts }) => {
            t!("hotkeys.split_order", n = parts).to_string()
        }
        (KeySlot::SplitOrderX, HotkeyAction::SplitOrder { parts }) => {
            format!("{} ({parts})", t!("hotkeys.split_order_x"))
        }
        _ => {
            let key = format!("hotkeys.{}", slot.stem());
            t!(&key).to_string()
        }
    }
}

/// An added hotkey requires an explicit reach or a reason to exclude it.
fn classify(action: HotkeyAction) -> Option<(Reach, Option<Toggle>)> {
    use HotkeyAction as A;
    use Reach::*;
    Some(match action {
        A::ManualStrategy(_)
        | A::ReportProblem
        | A::ResetWindows
        | A::CancelHoveredOrder
        | A::CloseActiveChart
        | A::CloseAllCharts
        | A::ClickImmunity { .. }
        | A::FigTool(_)
        | A::FigAlert
        | A::FigDelete
        | A::FigUndo
        | A::ToggleLive
        | A::CenterChart
        | A::SuperZoomIn
        | A::SuperZoomOut => return None,
        A::OrderSize(i) => (Group, Some(Toggle::Size(i))),
        A::SellPreset(i) => (Group, Some(Toggle::Sell(i))),
        A::PanicSell => (Coin, Some(Toggle::Panic)),
        A::CancelAllBuys => (Core, None),
        A::CancelAllBuysAllCores => (AllCores, None),
        A::SellsToRect => (Terminal, Some(Toggle::SellsToRect)),
        A::SwitchFigure => (Terminal, Some(Toggle::Drawing)),
        A::CancelBuy
        | A::PanicSellOne
        | A::JoinSells
        | A::ShiftOrder { .. }
        | A::SplitOrder { .. }
        | A::NewLong
        | A::NewShort => (Coin, None),
        A::SwitchCharts | A::StepChartTab { .. } | A::ScalePlus | A::ScaleMinus | A::ChartShot => {
            (Chart, None)
        }
    })
}

#[cfg(test)]
mod tests;
