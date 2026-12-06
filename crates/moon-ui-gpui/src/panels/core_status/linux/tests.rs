// Explicit imports, never `use super::*`: the parent glob-imports gpui, whose own `test` shadows
// the built-in attribute and makes `#[test]` expand recursively (CONTRIBUTING.md).
use std::collections::HashMap;
use std::sync::Arc;

use moon_core::feed::{
    ConnStatus, FeedMsg, LinuxUpdateAction, LinuxUpdatePhase, LinuxUpdateSeverity, LinuxUpdateState,
};
use moon_core::session::CoreId;
use moon_core::session::store::CoreData;

use super::{detail_text, problem_rows, server_linux};

fn state(host: &str, revision: i64, phase: &str) -> Arc<LinuxUpdateState> {
    Arc::new(LinuxUpdateState {
        host_id: host.to_string(),
        host: host.to_string(),
        revision,
        phase: LinuxUpdatePhase::parse(phase),
        available: Some(7),
        severity: LinuxUpdateSeverity::Noncritical,
        checked_utc: Some(1_700_000_000),
        check_error: String::new(),
        severity_error: String::new(),
        detail: String::new(),
        cores: vec!["one".to_string(), "two".to_string()],
        progress_percent: String::new(),
        progress_message: String::new(),
        events: Vec::new(),
    })
}

/// A connected core that reported `state` in its current session.
fn ready(state: Arc<LinuxUpdateState>) -> CoreData {
    let mut data = CoreData::new();
    data.apply(FeedMsg::Status(ConnStatus::Ready));
    data.apply(FeedMsg::LinuxUpdate(Some(state)));
    data
}

/// The button goes through a core whose current session reported the newest revision: a core
/// still showing an older one, or one that lost its link, would send a revision the core refuses
/// — or one the user never saw.
#[test]
fn a_request_goes_through_a_fresh_core_holding_the_newest_revision() {
    let mut store: HashMap<CoreId, CoreData> = HashMap::new();
    store.insert(1, ready(state("vps", 3, "idle")));
    store.insert(2, ready(state("vps", 5, "idle")));
    let linux = server_linux([1, 2].into_iter(), |id| store.get(&id)).expect("a state");
    assert_eq!(linux.state.revision, 5);
    assert_eq!(linux.via, Some(2));
    assert_eq!(linux.offered(), Some(LinuxUpdateAction::Start));

    store
        .get_mut(&2)
        .unwrap()
        .apply(FeedMsg::Status(ConnStatus::Disconnected));
    let linux = server_linux([1, 2].into_iter(), |id| store.get(&id)).expect("a state");
    assert_eq!(linux.state.revision, 5, "the newest state stays on screen");
    assert_eq!(linux.via, None);
    assert_eq!(
        linux.offered(),
        None,
        "nothing is offered against a stale state"
    );
}

/// A request in flight blocks a second press until the core answers it.
#[test]
fn a_pending_request_blocks_the_button() {
    let mut store: HashMap<CoreId, CoreData> = HashMap::new();
    let mut data = ready(state("vps", 4, "idle"));
    data.apply(FeedMsg::LinuxUpdateSent(Ok(9)));
    store.insert(1, data);
    let linux = server_linux([1].into_iter(), |id| store.get(&id)).expect("a state");
    assert!(linux.pending);
    assert_eq!(linux.offered(), None);
}

#[test]
fn no_core_reporting_means_no_line() {
    let store: HashMap<CoreId, CoreData> = HashMap::from([(1, CoreData::new())]);
    assert!(server_linux([1].into_iter(), |id| store.get(&id)).is_none());
}

/// A step the helper names keeps the core name it carries; an unknown text is shown as sent.
#[test]
fn a_known_step_keeps_its_core_name_and_an_unknown_one_is_shown_verbatim() {
    // Russian, where the translated step differs from the helper's English text.
    let _locale = crate::test_locale::force("ru");
    let shown = detail_text("Waiting for entry cancellations: BB1");
    assert!(shown.contains("BB1"), "{shown}");
    assert_ne!(shown, "Waiting for entry cancellations: BB1");
    assert_eq!(detail_text("Something new"), "Something new");
}

/// The texts the helper sends since core 7.74 F1 reach the reader translated: the new install
/// step reads like the old Ubuntu one, and "Checking severity" is not shown in English in the
/// Problems row it raises.
#[test]
fn the_helpers_linux_wording_is_translated_in_the_step_and_the_problem_row() {
    let _locale = crate::test_locale::force("ru");
    let installing = detail_text("Installing Linux packages");
    assert_ne!(installing, "Installing Linux packages");
    assert_eq!(installing, detail_text("Installing Ubuntu packages"));
    assert_ne!(detail_text("Checking severity"), "Checking severity");

    let mut checking = (*state("vps", 3, "idle")).clone();
    checking.severity_error = "Checking severity".to_string();
    let store: HashMap<CoreId, CoreData> = HashMap::from([(1, ready(Arc::new(checking)))]);
    let rows = problem_rows(&[1], |id| store.get(&id));
    assert_eq!(rows.len(), 1);
    assert!(
        !rows[0].1.message.contains("Checking severity"),
        "{}",
        rows[0].1.message
    );
}

/// One Problems row per VPS, never one per core on it, and only for a fault.
#[test]
fn problems_list_one_row_per_faulty_host() {
    let _locale = crate::test_locale::force("en");
    let mut failed = (*state("vps", 6, "failed")).clone();
    failed.check_error = "apt-get exited with code 100".to_string();
    let failed = Arc::new(failed);
    let store: HashMap<CoreId, CoreData> = HashMap::from([
        (3, ready(failed.clone())),
        (1, ready(failed)),
        (7, ready(state("other", 2, "idle"))),
    ]);
    let rows = problem_rows(&[3, 1, 7], |id| store.get(&id));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, 1, "attributed to the lowest core id on the host");
    assert_eq!(rows[0].1.kind, moon_core::feed::LINUX_UPDATE_PROBLEM_KIND);
    assert!(rows[0].1.message.contains("apt-get"));
}
