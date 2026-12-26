//! Short connection verdict labels shared by Core Status and the Mini App.

use super::FailureClass;

/// Locale key of the short label for one classified verdict.
///
/// Args:
///     class: The classified failure.
///
/// Returns:
///     A `core_status.fault.short.*` key.
pub fn failure_short_key(class: &FailureClass) -> &'static str {
    match class {
        FailureClass::KeyUnparsable { empty: true } => "core_status.fault.short.key_empty",
        FailureClass::KeyUnparsable { empty: false } => "core_status.fault.short.key_unparsable",
        FailureClass::Endpoint { unresolved: false } => "core_status.fault.short.endpoint_invalid",
        FailureClass::Endpoint { unresolved: true } => {
            "core_status.fault.short.endpoint_unresolved"
        }
        FailureClass::LocalPort { .. } => "core_status.fault.short.local_port",
        FailureClass::NoResponse {
            packets_received: 0,
            bytes: 0,
            ..
        } => "core_status.fault.short.no_response",
        FailureClass::NoResponse { .. } => "core_status.fault.short.unparsed",
        FailureClass::Access { .. } => "core_status.fault.short.access",
        FailureClass::CoreUnidentified { .. } => "core_status.fault.short.unidentified",
        FailureClass::Syncing { stalled: false, .. } => "core_status.fault.short.syncing",
        FailureClass::Syncing { stalled: true, .. } => "core_status.fault.short.stalled",
        FailureClass::Aborted => "core_status.fault.short.aborted",
        FailureClass::Undetermined { .. } => "core_status.fault.short.unknown",
    }
}

#[cfg(test)]
mod tests;
