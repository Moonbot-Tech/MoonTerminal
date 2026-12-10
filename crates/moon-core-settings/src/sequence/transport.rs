//! Transport for fresh bases and complete safe-share writes.

use moonproto::MoonClient;

use crate::{MoonClientError, SharedConfig};

/// Read the retained base and enqueue full configurations for a single core.
pub trait SharedConfigTransport {
    /// Build a fresh full base with the compact overlay, or fail before the first full snapshot.
    fn build_base(&self) -> Result<SharedConfig, MoonClientError>;

    /// Enqueue one complete snapshot. Success only acknowledges enqueueing.
    fn send_full(&self, config: &SharedConfig) -> Result<(), MoonClientError>;
}

impl SharedConfigTransport for MoonClient {
    /// Build the base from the full snapshot and latest compact settings retained by MoonProto.
    fn build_base(&self) -> Result<SharedConfig, MoonClientError> {
        self.settings().build_shared_config()
    }

    /// Hand the entire snapshot to MoonProto's outbound settings queue.
    fn send_full(&self, config: &SharedConfig) -> Result<(), MoonClientError> {
        self.settings().send_shared_config(config)
    }
}
