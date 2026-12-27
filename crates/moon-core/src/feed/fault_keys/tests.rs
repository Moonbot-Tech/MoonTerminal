use super::*;
use crate::feed::{ConnFault, ConnFaultKind, ConnStatus, diagnose};

fn every_fault() -> Vec<ConnFaultKind> {
    vec![
        ConnFaultKind::KeyUnparsable { empty: true },
        ConnFaultKind::KeyUnparsable { empty: false },
        ConnFaultKind::EndpointUnusable { unresolved: false },
        ConnFaultKind::EndpointUnusable { unresolved: true },
        ConnFaultKind::LocalBindFailed {
            consecutive_failures: 1,
        },
        ConnFaultKind::Aborted,
        ConnFaultKind::ConnectTimedOut { timeout_ms: 1 },
        ConnFaultKind::NotAuthenticated,
        ConnFaultKind::InitStepTimedOut {
            step: None,
            raw_step: String::new(),
        },
        ConnFaultKind::StartupStalled,
        ConnFaultKind::InitStepFailed {
            step: None,
            raw_step: String::new(),
            message: String::new(),
        },
    ]
}

#[test]
fn every_recorded_fault_reaches_a_short_diagnosis() {
    for kind in every_fault() {
        let fault = ConnFault {
            kind,
            identity: Default::default(),
            startup: Default::default(),
        };
        let diagnosis =
            diagnose(&ConnStatus::Disconnected, Some(&fault), &Default::default()).unwrap();
        assert!(failure_short_key(&diagnosis.class).starts_with("core_status.fault.short."));
    }
}
