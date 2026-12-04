use super::*;

/// A core that keeps answering "busy" is asked a bounded number of times, each after the wait —
/// never every chart read, and never forever.
#[test]
fn a_busy_core_is_asked_again_after_the_wait_and_only_so_often() {
    let at = Instant::now();
    let busy = Server::Busy { tries: 1, at };
    assert!(
        !busy.due(at),
        "right after the answer the core is still busy"
    );
    assert!(busy.due(at + SERVER_BUSY_RETRY));
    assert_eq!(busy.retry_at(at), Some(at + SERVER_BUSY_RETRY));

    let spent = Server::Busy {
        tries: SERVER_BUSY_TRIES,
        at,
    };
    assert!(!spent.due(at + SERVER_BUSY_RETRY * 10));
    assert_eq!(spent.retry_at(at), None);
}

/// Only a request still on its way holds a tape reader; one a reader already waited out does not
/// make the next one wait again.
#[test]
fn only_an_unwaited_download_holds_a_reader() {
    let accepted = |waited| Server::Accepted {
        ticket: 7,
        tries: 1,
        waited,
    };
    assert!(accepted(false).holds_a_reader());
    assert!(!accepted(true).holds_a_reader());
    assert!(Server::Sending { tries: 1 }.holds_a_reader());
    for settled in [Server::Answered, Server::Skipped, Server::Unasked] {
        assert!(!settled.holds_a_reader(), "{settled:?}");
    }
}
