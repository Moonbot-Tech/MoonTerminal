//! Orders the client is holding until their markets arrive.

use std::sync::Arc;

/// Wire facts available before the client can publish an order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParkedOrder {
    pub uid: u64,
    pub coin: Arc<str>,
    pub created_ms: Option<i64>,
}

/// Not read yet: MoonProto publishes the queue as `snapshot.orders().parked()`, but this answer
/// still says "unknown". Only a confirmed empty queue can mean all were released.
pub(super) fn waiting(_client: &moonproto::MoonClient) -> Option<Vec<ParkedOrder>> {
    None
}
