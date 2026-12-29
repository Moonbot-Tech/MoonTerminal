//! Deterministic source boundaries without thread timing or filesystem dependencies.
use super::*;
use moon_core::problem_report::logs::CleanRecord;

/// The first cleaned section must be readable before the next core finishes.
pub(in crate::problem_report::work) fn partial_file(snapshot: Snapshot) {
    let (_commands, recv) = std::sync::mpsc::channel();
    let (send, updates) = updates();
    let mut draft = Draft::new(recv, send, Vec::new());
    let at = snapshot.input.pressed_at;
    let core = Source::Core(snapshot.input.cores[0].uid);
    draft.snapshot = Some(snapshot);
    draft.cores_total = 1;
    let mut cleaner = Cleaner::new(Default::default()).unwrap();
    let sources = [Source::Terminal, core];
    let mut camera = |_: &[ShotBody], _: Option<Shot>| None;
    draft
        .prefix(&mut cleaner, &sources, None, &mut camera)
        .unwrap();
    let partial = LogBlock {
        source: Source::Terminal,
        state: CoverageState::Whole,
        notes: Default::default(),
        records: vec![CleanRecord {
            at_ms: at,
            text: "11:00:00.000\tINFO\tapp\tfinished section".into(),
            dropped_bytes: 0,
        }],
    };
    draft
        .prefix(&mut cleaner, &sources, Some(vec![partial]), &mut camera)
        .unwrap();
    assert!(matches!(updates.try_recv(), Ok(Update::Pictures(0, _))));
    let Update::Preview(0, file) = updates.try_recv().unwrap() else {
        panic!("missing partial file")
    };
    assert!(file.text.contains("finished section"));
    assert_eq!(file.sections.len(), 2);
    assert_eq!(file.pending, [core]);
    assert_eq!((file.cores_done, file.cores_total), (0, 1));
    assert!(updates.try_recv().is_err());
}
