//! AI access to the cores: the tool catalogue and its dispatch, the owner queue, the authorization
//! store with its HTTPS/OAuth listener, and the OpenAI tunnel client.
//!
//! One copy for every host: the station (`crates/moon-station`) and the terminal
//! (`moon-ui-gpui`, `backend/ai_access.rs`). Nothing here names a host's type. The station hands
//! [`mcp::Mcp`] its configuration and tunnel key; a host without those transports starts
//! [`mcp::LocalTools`] and describes itself in an [`mcp::Host`]. Either is started and ticked on the
//! thread that owns the sessions, and takes the host's own already verified callers as
//! [`mcp::LocalAccess`].

pub mod mcp;
