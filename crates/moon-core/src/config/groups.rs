//! Group (= window) properties and local manual-trading controls.

use serde::{Deserialize, Serialize};

use super::servers::default_true;

/// Default USD-equivalent order-size presets for F1-F6.
pub const DEFAULT_ORDER_SIZES_USD: [f64; 6] = [50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0];

/// Default selected order-size preset: F3.
fn default_order_size_sel() -> usize {
    2
}

/// Main take-profit representation used by the visible group controls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakeProfitMode {
    /// Fine sub-percent scalp take profit.
    Scalp,
    /// Ordinary 1..=100 percent take profit.
    #[default]
    Normal,
    /// Extended 100..=900 percent take profit.
    Extended,
}

impl TakeProfitMode {
    /// Return the clamped and quantized visible TP percentage for an interactive edit.
    pub fn canonical_take_profit_pct(self, pct: f64) -> Option<f64> {
        if !pct.is_finite() {
            return None;
        }
        Some(match self {
            Self::Scalp => (pct * 50.0).round().clamp(0.0, 100.0) / 50.0,
            Self::Normal => pct.round().clamp(1.0, 100.0),
            Self::Extended => (pct / 10.0).round().clamp(10.0, 90.0) * 10.0,
        })
    }

    /// Return whether a persisted TP is inside the range this mode can canonicalize without clamp.
    fn accepts_persisted_take_profit_pct(self, pct: f64) -> bool {
        pct.is_finite()
            && match self {
                Self::Scalp => (0.0..=2.0).contains(&pct),
                Self::Normal => (1.0..=100.0).contains(&pct),
                Self::Extended => (100.0..=900.0).contains(&pct),
            }
    }

    /// Return the first known mode whose persisted range holds `pct`, Scalp when none does.
    ///
    /// Scalp first because it is the neutral default; where ranges overlap either mode keeps the
    /// value, and a `pct` no mode accepts is corrupt and reset by `canonicalize` either way.
    fn accepting(pct: f64) -> Self {
        [Self::Scalp, Self::Normal, Self::Extended]
            .into_iter()
            .find(|mode| mode.accepts_persisted_take_profit_pct(pct))
            .unwrap_or(Self::Scalp)
    }

    /// Quantize a fixed-sell percentage to the protocol float without permitting overflow or NaN.
    pub fn canonical_fixed_sell_pct(self, pct: f64) -> Option<f64> {
        if !(pct.is_finite() && pct >= 0.0) {
            return None;
        }
        let quantized = if self == Self::Extended {
            f64::from((pct / 10.0) as f32) * 10.0
        } else {
            f64::from(pct as f32)
        };
        quantized.is_finite().then_some(quantized)
    }
}

/// Visible exit controls shared by every manual chart in one group.
///
/// Read through [`StoredExitSettings`], so a TP mode this build cannot name costs only the mode.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredExitSettings")]
pub struct GroupExitSettings {
    /// Main TP value displayed by the toolbar.
    pub take_profit_pct: f64,
    /// Encoding/range used for the main TP value.
    pub take_profit_mode: TakeProfitMode,
    /// Six visible fixed-sell percentages for S1-S6.
    pub fixed_sell_pcts: [f64; 6],
    /// Active fixed-sell slot in 1..=6, or `None` when the main TP is active.
    pub fixed_sell_slot: Option<usize>,
    /// Visible stop-loss percentage.
    pub stop_loss_pct: f32,
    /// Whether price-drop protection is enabled.
    pub stop_loss_enabled: bool,
    /// Whether a stop-market order is used.
    pub use_stop_market: bool,
}

impl Default for GroupExitSettings {
    /// Return a neutral exit generation that cannot close or protect a position by itself.
    fn default() -> Self {
        Self {
            take_profit_pct: 0.0,
            take_profit_mode: TakeProfitMode::Scalp,
            fixed_sell_pcts: [0.0; 6],
            fixed_sell_slot: None,
            stop_loss_pct: 0.0,
            stop_loss_enabled: false,
            use_stop_market: false,
        }
    }
}

/// On-disk shape of [`GroupExitSettings`], told apart from it only by how the TP mode reads.
///
/// A mode this build has no name for (written by a newer one) cannot fall back to a fixed
/// variant: the stored `take_profit_pct` is in that newer mode's range, and a mode that rejects
/// it makes `canonicalize` reset the group's whole exit generation. So the fallback is picked
/// from the stored value instead - see [`TakeProfitMode::accepting`].
#[derive(Default, Deserialize)]
#[serde(default)]
struct StoredExitSettings {
    take_profit_pct: f64,
    /// `None` when absent, `Some(None)` when present but unreadable by this build.
    #[serde(deserialize_with = "tolerant_take_profit_mode")]
    take_profit_mode: Option<Option<TakeProfitMode>>,
    fixed_sell_pcts: [f64; 6],
    fixed_sell_slot: Option<usize>,
    stop_loss_pct: f32,
    stop_loss_enabled: bool,
    use_stop_market: bool,
}

/// Read a present TP mode, keeping an unknown one apart from an absent one.
fn tolerant_take_profit_mode<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<TakeProfitMode>>, D::Error> {
    super::tolerant::or_default(d).map(Some)
}

impl From<StoredExitSettings> for GroupExitSettings {
    fn from(s: StoredExitSettings) -> Self {
        let take_profit_mode = match s.take_profit_mode {
            Some(Some(mode)) => mode,
            None => Self::default().take_profit_mode,
            Some(None) => TakeProfitMode::accepting(s.take_profit_pct),
        };
        Self {
            take_profit_pct: s.take_profit_pct,
            take_profit_mode,
            fixed_sell_pcts: s.fixed_sell_pcts,
            fixed_sell_slot: s.fixed_sell_slot,
            stop_loss_pct: s.stop_loss_pct,
            stop_loss_enabled: s.stop_loss_enabled,
            use_stop_market: s.use_stop_market,
        }
    }
}

/// Fixed-sell presets S1-S6 a brand-new profile starts with, in percent (the developer's newcomer
/// set of 19.12). The default TP mode (Scalp) and Normal keep them exactly
/// ([`TakeProfitMode::canonical_fixed_sell_pct`] is an `f32` round trip and these are whole
/// numbers); Extended stores tenths as `f32`, which turns 1 and 3 into 1.0000000149 and
/// 3.0000001192 — a drift of about 1e-7 %, the same on the wire and in the echo.
pub const NEWCOMER_FIXED_SELL_PCTS: [f64; 6] = [1.0, 3.0, 5.0, 10.0, 20.0, 30.0];

/// Stop loss a brand-new profile starts with, switched ON: −2 %. Stored negative, as every stop in
/// this struct is ([`GroupExitSettings::canonical_stop_loss_pct`] keeps `-20..=1`), and already on
/// the core's 0.1 % grid, so [`GroupExitSettings::wire_stop_loss_pct`] sends it unchanged.
pub const NEWCOMER_STOP_LOSS_PCT: f32 = -2.0;

impl GroupExitSettings {
    /// The exit generation of a brand-new profile: the stop loss on at
    /// [`NEWCOMER_STOP_LOSS_PCT`] and the S presets at [`NEWCOMER_FIXED_SELL_PCTS`], everything
    /// else as [`Default`].
    ///
    /// Deliberately NOT the `Default`: an established profile reaches `Default` too — a group it
    /// creates later (`GroupConfig::new`), a settings file written before the exit section, a
    /// repaired corrupt exit — and must never find an enabled stop on its next real order that it
    /// did not set. Only the first-run seed uses it: the rows `AppConfig` makes up while its
    /// `newcomer_exit_pending` is set, and the first core's group row its first save writes.
    pub fn newcomer() -> Self {
        Self {
            fixed_sell_pcts: NEWCOMER_FIXED_SELL_PCTS,
            stop_loss_pct: NEWCOMER_STOP_LOSS_PCT,
            stop_loss_enabled: true,
            ..Self::default()
        }
    }

    /// The take profit this generation actually asks for: the engaged S preset, or the main TP.
    ///
    /// One reading shared by everything that needs "what will this sell at" — the same rule
    /// `ClientSettingsCommand::effective_take_profit_percent` applies on the wire, so a slot
    /// engaged here and a slot engaged in the core cannot disagree about which number counts.
    pub fn effective_take_profit_pct(&self) -> f64 {
        match self.fixed_sell_slot {
            Some(slot) if (1..=6).contains(&slot) => self.fixed_sell_pcts[slot - 1],
            _ => self.take_profit_pct,
        }
    }

    /// Clamp a finite stop-loss percentage to the protocol-supported visible range.
    ///
    /// Leaves the value as precise as it was given, which is what every consumer but one wants.
    /// Only the group generation on its way into a ClientSettings packet is snapped, by
    /// [`Self::wire_stop_loss_pct`], and only there.
    pub fn canonical_stop_loss_pct(pct: f32) -> Option<f32> {
        pct.is_finite().then(|| pct.clamp(-20.0, 1.0))
    }

    /// Clamp a stop loss to the protocol range and snap it onto the grid the core keeps.
    ///
    /// Moonbot stores `price_drop_level` rounded to 0.1 %. Its own log shows both halves of one
    /// exchange (BinF2, 2026-09-07): `Srv: Client [...] settings: StopLoss=-11.4200000762939%`
    /// accepted, then `MoonKernel: Settings from server: StopLoss=-11.3999996185303%` kept. A
    /// generation asking for the finer value is therefore never confirmed, however often it is
    /// re-sent, and whatever waits on that confirmation — a manual chart order above all — burns
    /// its whole retry budget before giving up.
    pub fn wire_stop_loss_pct(pct: f32) -> Option<f32> {
        let clamped = Self::canonical_stop_loss_pct(pct)?;
        // A zero level is how a snapshot says "no stop at all". That reading is deliberate, so it
        // is left exactly as it is rather than pushed onto the nearest step below.
        if clamped == 0.0 {
            return Some(0.0);
        }
        // Through the tree's own rounder, which widens to `f64` first — as the core, being Delphi,
        // does too. Scaling the `f32` instead invents exact ties the input never had: `-11.45`
        // arrives as `-11.4499998` yet reaches `-114.5` exactly, a whole step further than the
        // core would go.
        let snapped = crate::util::fmt::round_to(f64::from(clamped), 1)?;
        // A stop the trader actually set never rounds INTO "no stop": closer to zero than half a
        // step, it keeps the nearest non-zero one and the protection survives the trip.
        Some(if snapped == 0.0 {
            0.1_f32.copysign(clamped)
        } else {
            snapped as f32
        })
    }

    /// Return whether a persisted stop loss is inside the visible protocol range without clamp.
    fn accepts_persisted_stop_loss_pct(pct: f32) -> bool {
        pct.is_finite() && (-20.0..=1.0).contains(&pct)
    }

    /// Canonicalize one complete exit generation, rejecting any corrupt persisted component.
    pub fn canonicalize(&mut self) -> bool {
        if !self
            .take_profit_mode
            .accepts_persisted_take_profit_pct(self.take_profit_pct)
            || !Self::accepts_persisted_stop_loss_pct(self.stop_loss_pct)
        {
            return false;
        }
        let Some(take_profit_pct) = self
            .take_profit_mode
            .canonical_take_profit_pct(self.take_profit_pct)
        else {
            return false;
        };
        self.take_profit_pct = take_profit_pct;
        for pct in &mut self.fixed_sell_pcts {
            let Some(canonical) = self.take_profit_mode.canonical_fixed_sell_pct(*pct) else {
                return false;
            };
            *pct = canonical;
        }
        if self
            .fixed_sell_slot
            .is_some_and(|slot| !(1..=6).contains(&slot))
        {
            return false;
        }
        let Some(stop_loss_pct) = Self::canonical_stop_loss_pct(self.stop_loss_pct) else {
            return false;
        };
        self.stop_loss_pct = stop_loss_pct;
        true
    }
}

/// Local manual-trading values persisted for one window group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupTradeSettings {
    /// F1-F6 order sizes expressed as USD equivalents.
    #[serde(default = "default_order_sizes_usd")]
    pub order_sizes_usd: [f64; 6],
    /// Selected F-key slot in 0..=5.
    #[serde(default = "default_order_size_sel")]
    pub order_size_sel: usize,
    /// Complete group-owned exit controls, independent from every core snapshot.
    #[serde(default)]
    pub exit: GroupExitSettings,
}

impl Default for GroupTradeSettings {
    /// Return safe USD presets and a complete neutral exit generation.
    fn default() -> Self {
        Self {
            order_sizes_usd: DEFAULT_ORDER_SIZES_USD,
            order_size_sel: default_order_size_sel(),
            exit: GroupExitSettings::default(),
        }
    }
}

impl GroupTradeSettings {
    /// Repair invalid persisted values and return whether anything changed.
    pub(crate) fn repair(&mut self) -> bool {
        let before = self.clone();
        for (index, size) in self.order_sizes_usd.iter_mut().enumerate() {
            if !(size.is_finite() && *size > 0.0) {
                *size = DEFAULT_ORDER_SIZES_USD[index];
            }
        }
        self.order_size_sel = self.order_size_sel.min(5);
        if !self.exit.canonicalize() {
            self.exit = GroupExitSettings::default();
        }
        *self != before
    }
}

/// Return the serde default for group USD-equivalent order sizes.
fn default_order_sizes_usd() -> [f64; 6] {
    DEFAULT_ORDER_SIZES_USD
}

/// Persisted properties and manual-trading state for one terminal window group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupConfig {
    /// Group name (key; matches `ServerConfig.group`).
    pub name: String,
    /// Whether the group is active. An inactive group's cores do not connect, and it has no window.
    #[serde(default = "default_true")]
    pub active: bool,
    /// Icon id in assets/icons (taskbar + group-window header).
    #[serde(default)]
    pub icon: u32,
    /// Manual-trading values shared by Main, docked, and detached charts in this group.
    #[serde(default)]
    pub trade: GroupTradeSettings,
}

impl GroupConfig {
    /// Create an active group with safe local manual-trading defaults.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            active: true,
            icon: 0,
            trade: GroupTradeSettings::default(),
        }
    }

    /// The group a brand-new profile is seeded with: [`Self::new`] carrying the newcomer exit
    /// ([`GroupExitSettings::newcomer`]).
    ///
    /// A SEED, like the first-run workspace mode and Lite: `AppConfig::load` marks a brand-new
    /// profile as pending, and the first save that has a core writes this exit into that core's
    /// group row — from then on an ordinary stored value the trader edits like any other.
    pub fn newcomer(name: impl Into<String>) -> Self {
        let mut group = Self::new(name);
        group.trade.exit = GroupExitSettings::newcomer();
        group
    }
}

#[cfg(test)]
mod tests;
