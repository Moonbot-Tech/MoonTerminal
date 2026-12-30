//! Stable panel names shared by portable layouts and the live dock.

/// Kinds whose first instance keeps the original dock identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BlockKind {
    Chart,
    Books,
    BtcMini,
    Orders,
    Assets,
    Figures,
    Report,
    CoreStatus,
    Log,
    Coins,
    Detects,
    DetectsStrip,
    News,
    Buttons,
    Tile,
    Button,
}

impl BlockKind {
    /// Built-in palette in registry order. Library cards have their own creation controls.
    pub const ALL: &'static [BlockKind] = &[
        Self::Chart,
        Self::Books,
        Self::BtcMini,
        Self::Orders,
        Self::Assets,
        Self::Figures,
        Self::Report,
        Self::CoreStatus,
        Self::Log,
        Self::Coins,
        Self::Detects,
        Self::DetectsStrip,
        Self::News,
        Self::Buttons,
    ];

    /// A library kind cannot be placed without a definition.
    pub const OWN: &'static [BlockKind] = &[Self::Tile, Self::Button];

    /// Only these panels require the profile's shared library.
    pub fn is_own(self) -> bool {
        Self::OWN.contains(&self)
    }

    /// Persistent dock key, independent of the display title.
    pub const fn panel_name(self) -> &'static str {
        match self {
            Self::Chart => "ChartTabs",
            Self::Books => "ExchangeBooks",
            Self::BtcMini => "BtcMini",
            Self::Orders => "Orders",
            Self::Assets => "Assets",
            Self::Figures => "Alerts",
            Self::Report => "Report",
            Self::CoreStatus => "CoreStatus",
            Self::Log => "Log",
            Self::Coins => "Coins",
            Self::Detects => "Detects",
            Self::DetectsStrip => "DetectsStrip",
            Self::News => "News",
            Self::Buttons => "Buttons",
            Self::Tile => "Tile",
            Self::Button => "Button",
        }
    }

    /// Resolve only the first instance.
    pub fn from_panel_name(name: &str) -> Option<BlockKind> {
        Self::ALL
            .iter()
            .chain(Self::OWN)
            .copied()
            .find(|k| k.panel_name() == name)
    }
}

/// Parse the complete identifier so a malformed copy cannot alias the original.
pub fn kind_of(name: &str) -> Option<BlockKind> {
    BlockKind::from_panel_name(base_name(name)?)
}

/// Panel instances and individual button places share one suffix grammar.
pub(super) fn base_name(name: &str) -> Option<&str> {
    let Some((base, suffix)) = name.split_once('~') else {
        return Some(name);
    };
    if !(4..=8).contains(&suffix.len())
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return None;
    }
    Some(base)
}

/// Only recognized copies need a dedicated dock factory.
pub fn is_copy(name: &str) -> bool {
    name.contains('~') && kind_of(name).is_some()
}

/// Reuse the bare name first, then probe successive suffixes from the supplied seed.
pub fn issue(kind: BlockKind, seed: u64, taken: &dyn Fn(&str) -> bool) -> String {
    issue_name(kind.panel_name(), seed, taken)
}

/// Issue a stable first placement and probe past any seeded collisions.
pub(super) fn issue_name(base: &str, seed: u64, taken: &dyn Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_owned();
    }
    let mut next = (seed ^ (seed >> 32)) as u32;
    loop {
        let name = format!("{base}~{next:08x}");
        if !taken(&name) {
            return name;
        }
        next = next.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests;
