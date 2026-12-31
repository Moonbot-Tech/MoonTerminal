//! Resolve one immutable button face from the same publications as the chart mark and the keys.

use gpui::{AnyWindowHandle, App, EntityId};
use moon_app::manual_trading::{ManualExit, ManualSource, ManualStop};
use moon_core::config::{GroupExitSettings, presets::library::Button};
use moon_core::feed::ConnStatus;
use moon_core::session::CoreId;
use rust_i18n::t;

use super::action::{Description, Reach, Route, Toggle};
use crate::hotkeys::{self, HotkeyAction};
use crate::{Backend, display_text::flatten_lines};

/// Keep only the latest chart label per owner. The catalogue needs a locked snapshot.
#[derive(Default)]
pub(crate) struct CoinLabels(std::cell::RefCell<std::collections::HashMap<String, CoinLabel>>);

/// Identical market strings on different venues can represent different coins.
struct CoinLabel {
    core: CoreId,
    market: String,
    coin: String,
}

impl CoinLabels {
    /// A provider change can rename the same raw market on the same core.
    /// An empty cache means no button could have painted an obsolete label.
    pub(crate) fn clear(&mut self) -> bool {
        let labels = self.0.get_mut();
        let used = !labels.is_empty();
        labels.clear();
        used
    }

    /// A dock panel, detached copy and overflow menu all read the same active market.
    pub(super) fn coin(
        &self,
        group: &str,
        core: CoreId,
        market: &str,
        read: impl FnOnce() -> String,
    ) -> String {
        if let Some(label) = self.0.borrow().get(group)
            && label.core == core
            && label.market == market
        {
            return label.coin.clone();
        }
        let label = read();
        let coin = flatten_lines(if label.is_empty() { market } else { &label });
        self.0.borrow_mut().insert(
            group.to_owned(),
            CoinLabel {
                core,
                market: market.to_owned(),
                coin: coin.clone(),
            },
        );
        coin
    }
}

/// A label never grants authority. Callers keep the opaque activation with the drawn face.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ButtonState {
    /// Custom caption or the next command's name, without the reach suffix.
    pub caption: String,
    /// A custom caption must leave the real trading command visible.
    pub command: Option<String>,
    /// The other direction's label and disclosure keep a toggle's row width stable.
    pub alternate_caption: Option<(String, Option<String>)>,
    /// A market, account or changing status can arrive after this frame.
    pub variable_reach: bool,
    /// The separate suffix on the face. Empty for an unaddressed action.
    pub reach: String,
    pub pressed: bool,
    pub reason: Option<String>,
    pub tooltip: String,
    pub activation: Option<Activation>,
}

/// The owner's live mark, including the pane in case two charts show the same coin.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Mark {
    pub window: AnyWindowHandle,
    pub host: String,
    pub pane: EntityId,
    pub market: (CoreId, String),
}

/// Bind an action to its actual destination, keeping an all-cores command independent of the rail.
#[derive(Clone, Debug, PartialEq)]
enum Target {
    Chart(Mark),
    Preview((CoreId, String)),
    Core(CoreId),
    All,
    Local,
}

/// The order carries the exit generation. Selecting a slot does not.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    exit: GroupExitSettings,
    strategy: (bool, u64),
    stop_and_exit: (ManualStop, Option<ManualExit>),
    strategy_owns_sell: bool,
}

/// Ignore untouched size presets. Compare both the selected size and any requested slot.
#[derive(Clone, Debug, PartialEq)]
struct Selection {
    size_slot: usize,
    size_usd: f64,
    sell_slot: Option<usize>,
    requested: Option<f64>,
    source: ManualSource,
    entry: Option<Entry>,
}

impl Selection {
    /// An exit or cancel carries no order size. Do not compare it with unrelated edits.
    fn read(b: &Backend, group: &str, core: CoreId, route: &Route) -> Option<Box<Self>> {
        use HotkeyAction as A;
        let Route::Key(action @ (A::NewLong | A::NewShort | A::OrderSize(_) | A::SellPreset(_))) =
            route
        else {
            return None;
        };
        let (sizes, selected, source) = b.effective_order_size_state(group, Some(core));
        let exit = b.effective_group_exit(group, Some(core)).0;
        let requested = match action {
            A::OrderSize(i) => sizes.get(*i).copied(),
            A::SellPreset(i) => exit.fixed_sell_pcts.get(*i).copied(),
            _ => None,
        };
        Some(Box::new(Self {
            size_slot: selected,
            size_usd: sizes[selected],
            sell_slot: exit.fixed_sell_slot,
            requested,
            source,
            entry: matches!(action, A::NewLong | A::NewShort).then(|| Entry {
                exit,
                strategy: b.manual_strat_state(core),
                stop_and_exit: b.manual_stop_and_exit(Some(core)),
                strategy_owns_sell: b.manual().strategy_owns_sell(core),
            }),
        }))
    }
}

/// A click can reject this snapshot but cannot replace its address with a newer one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Activation {
    pub(super) button: Button,
    pub(super) group: String,
    placement: String,
    pub(super) owner: AnyWindowHandle,
    pub(super) route: Route,
    target: Target,
    selection: Option<Box<Selection>>,
    join_short: Option<bool>,
    /// Direction the user saw. The dispatch borrow checks it against the current owner.
    pub(crate) pressed: bool,
}

impl Activation {
    /// Keep a rapid second click on this placement inside the burst even if its chart moved.
    pub(crate) fn panic_press(
        &self,
        b: &mut Backend,
        core: CoreId,
        market: String,
    ) -> moon_app::manual_trading::PanicPress {
        b.manual_mut().panic_sell_button_result(
            core,
            market,
            !self.pressed,
            (&self.group, &self.placement),
        )
    }

    /// A release on a different face and a stale send have the same refusal policy.
    pub(crate) fn refused(&self, current: Option<&Self>, reason: Option<String>, cx: &mut App) {
        if !current.is_some_and(|next| self.already_applied(next)) {
            hotkeys::warn_in_active_window(
                cx,
                reason.unwrap_or_else(|| t!("own_button.changed").to_string()),
            );
        }
    }

    /// A second click before the toggle is redrawn already has its intended result.
    /// Other changes of command, destination or terms still require a warning.
    fn already_applied(&self, current: &Self) -> bool {
        if self.pressed == current.pressed
            || self.button != current.button
            || self.route != current.route
            || self.target != current.target
            || self.owner != current.owner
        {
            return false;
        }
        match self.route {
            Route::Key(HotkeyAction::OrderSize(_) | HotkeyAction::SellPreset(_)) => current.pressed,
            Route::Key(
                HotkeyAction::PanicSell | HotkeyAction::SellsToRect | HotkeyAction::SwitchFigure,
            ) => true,
            _ => false,
        }
    }

    /// A button with no chart address must never acquire one from hover.
    pub(crate) fn mark(&self) -> Option<&Mark> {
        match &self.target {
            Target::Chart(mark) => Some(mark),
            _ => None,
        }
    }

    /// The group-wide command uses exactly the core whose name was painted.
    pub(crate) fn core(&self) -> Option<CoreId> {
        self.target.core()
    }

    /// Re-read all values that contributed to this command in the sending borrow.
    fn unchanged(&self, b: &Backend) -> bool {
        ButtonState::at(&self.button, &self.group, &self.placement, b)
            .activation
            .as_ref()
            == Some(self)
    }

    /// A published mark is safe during render. At the event boundary also check the live
    /// pane, as the chart may have changed before its next publication.
    pub(crate) fn current(&self, b: &Backend, cx: &App) -> bool {
        if let Some(mark) = self.mark() {
            self.chart(b, mark.window, cx).is_some()
        } else {
            self.unchanged(b)
        }
    }

    /// Return the actual pane for capture. A move, tab change or closed owner voids the shot.
    pub(crate) fn chart(
        &self,
        b: &Backend,
        window: AnyWindowHandle,
        cx: &App,
    ) -> Option<gpui::Entity<crate::panels::ChartPanel>> {
        let mark = self.mark()?;
        if mark.window != window || !self.unchanged(b) {
            return None;
        }
        let target = b.button_chart(&self.group)?;
        if !target.live(b, &self.group, cx) {
            return None;
        }
        target.chart.pane.upgrade()
    }
}

impl Target {
    /// Order availability is useful in an inert preview too.
    fn market(&self) -> Option<&(CoreId, String)> {
        match self {
            Self::Chart(mark) => Some(&mark.market),
            Self::Preview(market) => Some(market),
            _ => None,
        }
    }

    /// A join can change sides while the market stays put. A shift may lose its last
    /// eligible order. Check the same phases as the keys before enabling either control.
    fn check_orders(&self, b: &Backend, route: &Route) -> Result<Option<bool>, String> {
        let Some((core, market)) = self.market() else {
            return Ok(None);
        };
        match route {
            Route::Key(HotkeyAction::JoinSells) => b
                .manual()
                .join_side(*core, market)
                .map(Some)
                .ok_or_else(|| t!("errors.join_side", market = market).to_string()),
            Route::Key(HotkeyAction::ShiftOrder { sell, .. }) => {
                hotkeys::shift_phase(b, *core, market, *sell)
                    .map_err(|_| t!("own_button.no_orders").to_string())?;
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    /// The only core authorized to contribute order settings or a name to this face.
    fn core(&self) -> Option<CoreId> {
        match self {
            Self::Chart(mark) => Some(mark.market.0),
            Self::Core(id) | Self::Preview((id, _)) => Some(*id),
            Self::Local | Self::All => None,
        }
    }

    /// Resolve scope from the owner, even if a panel shows the button in another window.
    fn read(b: &Backend, group: &str, info: &Description) -> Result<Self, String> {
        let no_core = || t!("tables.no_core").to_string();
        let target = match info.reach {
            Reach::Coin | Reach::Chart => {
                let no_chart = || t!("own_button.no_chart").to_string();
                if let Some(scene) = crate::shell::editor::gate::scene_market(b, group) {
                    Self::Preview(
                        scene
                            .0
                            .clone()
                            .filter(|(_, name)| !name.is_empty())
                            .ok_or_else(no_chart)?,
                    )
                } else {
                    if b.group_windows.get(group).is_some_and(|owner| {
                        crate::shell::editor::gate::is_edited(b, (*owner).into())
                    }) {
                        return Err(t!("own_button.editing").to_string());
                    }
                    let target = b
                        .button_chart(group)
                        .filter(|target| !target.chart.market.1.is_empty())
                        .ok_or_else(no_chart)?;
                    if matches!(
                        info.route,
                        Route::Key(HotkeyAction::StepChartTab { .. } | HotkeyAction::SwitchCharts)
                    ) && b
                        .preset_windows
                        .charts
                        .contains_key(&target.window.window_id())
                    {
                        return Err(t!("own_button.no_strip").to_string());
                    }
                    let chart = target.chart;
                    Self::Chart(Mark {
                        window: target.window,
                        host: chart.host.clone(),
                        pane: chart.pane.entity_id(),
                        market: chart.market.clone(),
                    })
                }
            }
            Reach::Core => Self::Core(b.scoped_trade_core(group).ok_or_else(no_core)?),
            Reach::Group if info.toggle.is_some() => {
                let core = b.scoped_trade_core(group).ok_or_else(no_core)?;
                Self::Core(if matches!(info.toggle, Some(Toggle::Size(_))) {
                    b.size_core(group).ok_or_else(no_core)?
                } else {
                    core
                })
            }
            Reach::AllCores => {
                if !b
                    .session
                    .store()
                    .cores()
                    .any(|(_, data)| data.status == ConnStatus::Ready)
                {
                    return Err(t!("own_button.offline").to_string());
                }
                // Membership is determined by the send, even if a core just reconnected.
                Self::All
            }
            Reach::Group | Reach::Terminal => Self::Local,
        };
        if let Some(core) = target.core() {
            if target.market().is_some() && !b.workspace_action_allows_core(Some(group), core) {
                return Err(t!("own_button.foreign").to_string());
            }
            // Sizing uses the first configured server with this id. Never take another
            // group's generation while a settings update is replacing the live sessions.
            if !b.workspace_core_availability(group, core).is_available()
                || !b
                    .config
                    .servers
                    .iter()
                    .find(|s| s.id == core)
                    .is_some_and(|s| s.group == group)
            {
                return Err(no_core());
            }
            if !b
                .session
                .store()
                .core(core)
                .is_some_and(|c| c.status == ConnStatus::Ready)
            {
                return Err(t!("own_button.offline").to_string());
            }
        }
        Ok(target)
    }
}

impl ButtonState {
    /// Use the same command, reach and refusal in the block, overflow menu and editor.
    pub(crate) fn resolve(button: &Button, group: &str, b: &Backend) -> Self {
        Self::at(button, group, "", b)
    }

    /// A named live placement retains its own Panic guard across repaints and host changes.
    pub(crate) fn at(button: &Button, group: &str, placement: &str, b: &Backend) -> Self {
        let Some(info) = button
            .action
            .and_then(|action| Description::effective(action, group, b))
        else {
            let caption = t!("own_button.choose").to_string();
            return Self {
                tooltip: caption.clone(),
                reason: Some(caption.clone()),
                caption,
                command: None,
                alternate_caption: None,
                variable_reach: false,
                reach: String::new(),
                pressed: false,
                activation: None,
            };
        };
        let target = Target::read(b, group, &info);
        let core = target.as_ref().ok().and_then(Target::core);
        let core_name = core
            .and_then(|id| b.session.sessions().iter().find(|s| s.id == id))
            .map(|s| flatten_lines(&s.name));
        let market = target
            .as_ref()
            .ok()
            .and_then(Target::market)
            .map(|(core, name)| (*core, name.as_str()));
        let pressed = target.is_ok()
            && info
                .toggle
                .and_then(|t| t.pressed(b, group, market))
                .unwrap_or(false);
        let command = info.command_name(pressed);
        let label = button
            .label
            .as_deref()
            .and_then(moon_core::config::presets::library::clean_caption);
        let caption = label
            .as_deref()
            .map(flatten_lines)
            .unwrap_or_else(|| command.clone());
        let alternate_caption = (info.toggle == Some(Toggle::Panic)).then(|| {
            let other = info.command_name(!pressed);
            if label.is_some() && caption != other {
                (caption.clone(), Some(other))
            } else {
                (other, None)
            }
        });
        let disclose = caption != command && info.trading();
        let variable_reach = matches!(info.reach, Reach::Coin | Reach::Core)
            || (info.reach == Reach::Terminal && info.toggle.is_some());
        let reach = match info.reach {
            Reach::Coin => market
                .map(|(core, market)| {
                    b.own_button_labels.coin(group, core, market, || {
                        b.session.market_source().market_label(core, market).coin
                    })
                })
                .unwrap_or_default(),
            Reach::Core => core_name.clone().unwrap_or_default(),
            Reach::AllCores => t!("core_status.all_cores").to_string(),
            Reach::Group if info.toggle.is_some() => t!("own_button.group").to_string(),
            Reach::Terminal if pressed => t!("hotkeys.pull.flag_on").to_string(),
            _ => String::new(),
        };
        let mut tooltip = with_reach(&command, &reach);
        if caption != command {
            tooltip = with_reach(&caption, &tooltip);
        }
        if info.reach == Reach::Coin
            && let Some(name) = &core_name
        {
            tooltip = with_reach(&tooltip, name);
        }
        let selection = core.and_then(|id| Selection::read(b, group, id, &info.route));
        if let Some(size) = selection.as_ref().filter(|s| s.entry.is_some()) {
            tooltip = with_reach(
                &tooltip,
                &format!("{} {}", size.size_usd, crate::controls::toolbar::SIZE_UNIT),
            );
        }
        let resolved = target.and_then(|target| {
            let owner = b
                .group_windows
                .get(group)
                .copied()
                .map(AnyWindowHandle::from)
                .ok_or_else(|| t!("own_button.changed").to_string())?;
            let join_short = target.check_orders(b, &info.route)?;
            if matches!(info.toggle, Some(Toggle::Sell(_)))
                && core.is_some_and(|id| b.manual().strategy_owns_sell(id))
            {
                return Err(t!("own_button.strategy_sell").to_string());
            }
            if matches!(target, Target::Preview(_))
                || crate::shell::editor::gate::is_edited(b, owner)
            {
                return Err(t!("own_button.editing").to_string());
            }
            Ok(Activation {
                button: button.clone(),
                group: group.to_owned(),
                placement: placement.to_owned(),
                owner,
                route: info.route,
                target,
                pressed,
                selection,
                join_short,
            })
        });
        let (activation, reason) = match resolved {
            Ok(snapshot) => (Some(snapshot), None),
            Err(reason) => {
                tooltip.push_str(". ");
                tooltip.push_str(&reason);
                (None, Some(reason))
            }
        };
        Self {
            caption,
            command: disclose.then_some(command),
            alternate_caption,
            variable_reach,
            reach,
            pressed,
            reason,
            tooltip,
            activation,
        }
    }

    /// Disabled faces never retain a click capability.
    pub(crate) fn enabled(&self) -> bool {
        self.activation.is_some()
    }

    /// Full single-line label for a place without separate text segments.
    pub(crate) fn text(&self) -> String {
        match &self.command {
            Some(command) => with_reach(&with_reach(&self.caption, command), &self.reach),
            None => with_reach(&self.caption, &self.reach),
        }
    }
}

/// Leave off the separator when a command has no named recipient.
fn with_reach(name: &str, reach: &str) -> String {
    if reach.is_empty() {
        name.to_owned()
    } else {
        format!("{name} · {reach}")
    }
}
