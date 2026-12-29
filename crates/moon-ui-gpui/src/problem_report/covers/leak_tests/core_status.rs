//! Differentiate server, core and stored historic names in each presentation.

use crate::backend::core_warn::{WarnAxis, WarnEpisode};
use crate::panels::CoreStatusView;
use gpui::{AnyElement, App, Window};
use moon_core::feed::{CoreEndpoint, CoreProblem, CoreProblemCategory, UpdateTarget};
use moon_core::session::core_update::{CoreUpdateOutcome, CoreUpdateRecord, UpdateFailure};

/// Use reserved documentation addresses with identical lengths.
fn endpoint(suffix: char) -> CoreEndpoint {
    CoreEndpoint {
        address: [192, 0, 2, if suffix == 'A' { 11 } else { 12 }].into(),
        port: 5100,
    }
}

/// Restore a real dock mode with a Linux refusal and separate named and failed updates.
pub(super) fn seed(b: &mut crate::Backend, mode: &str, suffix: char) {
    let endpoint = endpoint(suffix);
    let id = crate::persistence::table_persist::ctx_id("core-status-mode", false);
    b.layout.core_status_mode.insert(id, mode.into());
    b.layout
        .core_server_names
        .insert(endpoint.address.to_string(), format!("HOST_{suffix}"));
    let core = b.session.store_mut().core_mut(1).expect("fixture");
    core.endpoint = Some(endpoint);
    if mode == "updates" {
        core.server_version = Some(773);
        core.server_version_suffix = Some(format!("X{suffix}"));
    }
    if mode == "by-ip" {
        use moon_core::feed::{FeedMsg, LinuxUpdatePhase, LinuxUpdateSeverity, LinuxUpdateState};
        core.apply(FeedMsg::LinuxUpdate(Some(std::sync::Arc::new(
            LinuxUpdateState {
                host_id: "UNIT_01".into(),
                host: "UNIT_01".into(),
                revision: 1,
                phase: LinuxUpdatePhase::parse("idle"),
                available: Some(2),
                severity: LinuxUpdateSeverity::Noncritical,
                checked_utc: None,
                check_error: String::new(),
                severity_error: String::new(),
                detail: String::new(),
                cores: vec![],
                progress_percent: String::new(),
                progress_message: String::new(),
                events: vec![],
            },
        ))));
        core.linux_update_error = Some(format!("LINUX_{suffix}"));
    }
    core.problems.supported = true;
    core.problems.items.push(CoreProblem {
        kind: 1,
        kind_name: "paging".into(),
        category: CoreProblemCategory::Machine,
        title: format!("HOST_{suffix} Paging on CORE_{suffix}"),
        message: String::new(),
        technical_details: String::new(),
        first_seen_ms: None,
        confirmed_ms: Some(1_700_000_000_000),
        confirmations: 1,
    });
    let success = CoreUpdateRecord {
        core: 1,
        core_name: format!("PAST_{suffix}"),
        lane_addr: endpoint.address,
        from: Some(770),
        from_suffix: None,
        started_ms: 1_700_000_000_000,
        ended_ms: 1_700_000_001_000,
        target: UpdateTarget::Named(format!("B_{suffix}")),
        outcome: CoreUpdateOutcome::Succeeded {
            from: Some(770),
            to: 771,
            to_suffix: None,
        },
    };
    let failed = CoreUpdateRecord {
        target: UpdateTarget::Release,
        outcome: CoreUpdateOutcome::Failed(UpdateFailure::CoreError(format!("ERR_{suffix}"))),
        ..success.clone()
    };
    b.session.seed_core_update_history(vec![success, failed]);
}

/// Queued updates and warnings have their own production row builders.
pub(super) fn table(queued: bool, suffix: char, window: &mut Window, cx: &mut App) -> AnyElement {
    let ep = endpoint(suffix);
    let server = format!("HOST_{suffix}");
    let name = format!("CORE_{suffix}");
    if queued {
        return CoreStatusView::queued_fixture(ep, server, name, cx);
    }
    let episode = WarnEpisode {
        id: 1,
        axis: WarnAxis::Unreachable,
        server_ip: Some(ep.address),
        core_id: Some(1),
        start_ms: 1_700_000_000_000,
        end_ms: Some(1_700_000_010_000),
        peak: 90,
        snap: Default::default(),
    };
    CoreStatusView::warnings_fixture(episode, server, name, window, cx)
}
