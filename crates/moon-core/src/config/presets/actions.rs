//! Portable actions offered by the button editor.

use crate::config::{KeySlot, ORDER_SIZE_KEYS, SELL_PRESET_KEYS};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The five singleton launchers on the trading toolbar.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowAction {
    ProfitMonitor,
    Screener,
    Strategies,
    Analytics,
    Settings,
}

impl WindowAction {
    /// Picker order is stable, independent of the current window's width.
    pub const ALL: [Self; 5] = [
        Self::Strategies,
        Self::Analytics,
        Self::Screener,
        Self::ProfitMonitor,
        Self::Settings,
    ];
}

/// A key slot names an action, never a keystroke or a local manual strategy.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonAction {
    Key(#[serde(serialize_with = "write_slot", deserialize_with = "read_slot")] KeySlot),
    Window(WindowAction),
}

impl ButtonAction {
    /// The editor and both file boundaries share one allowlist.
    pub fn all() -> impl Iterator<Item = Self> {
        use KeySlot as K;
        [
            K::CancelBuy,
            K::PanicSell,
            K::PanicSellOne,
            K::CancelAllBuys,
            K::CancelAllBuysAllCores,
            K::JoinSells,
            K::NewLong,
            K::NewShort,
            K::SplitOrder,
            K::SplitOrderX,
            K::SellsToRect,
        ]
        .into_iter()
        .chain((0..ORDER_SIZE_KEYS).map(K::OrderSize))
        .chain((0..SELL_PRESET_KEYS).map(K::SellPreset))
        .chain([
            K::SwitchCharts,
            K::PreviousChartTab,
            K::NextChartTab,
            K::SwitchFigure,
            K::ScalePlus,
            K::ScaleMinus,
            K::ChartShot,
        ])
        .chain([
            K::ShiftBuyUp,
            K::ShiftBuyDown,
            K::ShiftSellUp,
            K::ShiftSellDown,
        ])
        .map(Self::Key)
        .chain(WindowAction::ALL.into_iter().map(Self::Window))
    }

    /// Reject hidden commands and out-of-range indices, including during local edits.
    pub fn offered(self) -> bool {
        Self::all().any(|entry| entry == self)
    }
}

/// Persist the same stable slot identity that the gesture settings use.
fn write_slot<S: Serializer>(slot: &KeySlot, serializer: S) -> Result<S::Ok, S::Error> {
    if !ButtonAction::Key(*slot).offered() {
        return Err(serde::ser::Error::custom("unsupported button key"));
    }
    serializer.serialize_str(&slot.name())
}

/// Do not accept an alias or fall back from an unknown key to another command.
fn read_slot<'de, D: Deserializer<'de>>(deserializer: D) -> Result<KeySlot, D::Error> {
    let name = String::deserialize(deserializer)?;
    KeySlot::for_name(&name)
        .filter(|slot| ButtonAction::Key(*slot).offered() && slot.name() == name)
        .ok_or_else(|| serde::de::Error::custom("unsupported button key"))
}

#[cfg(test)]
mod tests;
