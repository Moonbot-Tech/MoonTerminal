//! Window-independent workspace editing and reversible preset changes.

mod changes;
mod draft;
mod fold;
mod history;
mod ops;
mod place;
pub mod scale;
mod view;

pub use changes::Changes;
pub use draft::{BlockState, Draft, DraftRecord, Drawn, Save, TabNumbers};
pub use ops::{Area, Divider, EditOp, Landing, NodePath, Refusal, Side, Source, Target};
pub use view::{EditError, EditView};

#[cfg(test)]
mod tests;
