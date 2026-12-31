//! Window-independent workspace editing and reversible preset changes.

pub mod bars;
mod changes;
mod draft;
mod fold;
mod history;
mod hosts;
mod ops;
mod place;
pub mod scale;
pub mod spare;
mod view;
pub mod windows;

pub use changes::Changes;
pub use draft::{BlockState, Draft, DraftRecord, Drawn, Save, TabNumbers};
pub use ops::{Area, Divider, EditOp, Landing, NodePath, Refusal, Side, Source, Target};
pub use view::{EditError, EditView};
pub use windows::{WindowOp, WindowRefusal};

#[cfg(test)]
mod tests;
