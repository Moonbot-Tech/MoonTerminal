//! Anonymous, frame-bound redactions for client-area captures.

mod element;
mod layers;
mod map;
mod windows;

pub(crate) use element::{
    covered, covered_cell, covered_if, covered_input, covered_span, guarded_layer, inline_caption,
    pinned_core, preset, private_cell, private_venue,
};
pub use element::{covered_name, covered_sum, covered_whole};
pub(crate) use layers::observe_layers;
pub use map::{Armed, CoverMap, FrameNumbers, Plate, Refusal, arm};
pub(crate) use map::{active, chart_frame, invalidate_chart, record, refuse, request_chart};
pub use windows::ReportWindow;
pub(crate) use windows::{Host, host_stamp, kind_of};

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) mod leak_tests;
#[cfg(test)]
pub(crate) use leak_tests::Text as ProbeText;

#[cfg(test)]
mod source_tests;

/// Only stable public identifiers may travel with a label into a picture.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Alias {
    Core(u64),
    Strategy(u64, u64),
    Group,
    Preset,
}

/// A label can be replaced by its alias. Other plates carry no text at all.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Kind {
    Name(Alias),
    /// Account amounts, individual and aggregate returns and liquidation prices are private.
    /// Leverage and margin mode describe the setup and remain visible for diagnosis.
    Sum,
    Whole,
}
