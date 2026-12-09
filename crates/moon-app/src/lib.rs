//! GUI-free application rules of MoonTerminal, for every host that shows the same data.
//!
//! A rule that decides what the user sees or sends — which detect earns a card, how long it stays,
//! what a manual order is sized and priced at — used to live beside the panel that draws it,
//! inside the `moonterminal` binary. From there only the desktop window can reach it. The
//! station, which is to serve the same feeds to the Telegram Mini App, cannot link a window
//! toolkit, and a JavaScript client cannot call Rust at all. So such a rule lives here, for every
//! host to call this one copy — the terminal's panels, and `moon-tg`'s Mini App routes, which the
//! terminal and the station both host (the Detects feed's `POST /api/detects`). Two copies
//! would drift, and the drift would be a phone showing a detect the desktop never did, or pricing
//! an order differently.
//!
//! The crate depends on `moon-core` and on nothing that opens a window. `tests/boundary.rs` holds
//! that line by reading this crate's own manifest and sources.

pub mod detects;
pub mod manual_trading;
