use std::sync::Mutex;

use super::*;
use crate::fetch::bulk::tests::{Fake, Trouble as Mishap, line};

const HOST: &str = "archive.test";
const URL: &str = "https://archive.test/file";

fn body(size: usize) -> Vec<u8> {
    (0..size).map(|at| (at * 31 % 251) as u8).collect()
}

fn fetch(fake: Fake) -> (Result<Vec<u8>, Halt>, u64, Arc<Fake>) {
    let (line, fake) = line(fake);
    let (received, stop) = (Arc::new(AtomicU64::new(0)), AtomicBool::new(false));
    let mut out = Vec::new();
    let mut feed = line.open(HOST, URL.into(), &received, &stop);
    let read = feed.read_to_end(&mut out).map_err(Halt::from);
    (read.map(|_| out), received.load(Ordering::Relaxed), fake)
}

fn holding(body: &[u8], troubles: Vec<Mishap>) -> Fake {
    Fake {
        files: [(URL.to_owned(), body.to_vec())].into(),
        troubles: Mutex::new(troubles),
        ..Fake::default()
    }
}

/// A cut answer is not asked for again from its beginning, and its bytes are not counted twice.
#[test]
fn a_broken_range_goes_on_from_where_it_broke() {
    let body = body(RANGE as usize + 1_000_000);
    let (read, received, fake) = fetch(holding(&body, vec![Mishap::Cut(700_001)]));
    assert!(read.unwrap() == body);
    assert_eq!(received, body.len() as u64);
    let asked: Vec<Ask> = fake.asked.lock().unwrap().iter().map(|ask| ask.1).collect();
    let from = |at: u64| Ask::Range(at, at + RANGE - 1);
    assert_eq!(asked, [from(0), from(700_001), from(700_001 + RANGE)]);
}

/// Tries are counted between bytes, not over the whole file, and a refusal is not tried again.
#[test]
fn a_host_is_given_up_only_when_nothing_comes() {
    let body = body(3_000_000);
    let steady = vec![Mishap::Cut(600_000); 4];
    assert!(fetch(holding(&body, steady)).0.unwrap() == body);
    let (read, _, fake) = fetch(holding(&body, vec![Mishap::NoLine; 3]));
    let offline = Halt::End(BulkError::Offline("no line".into()));
    assert_eq!(read.unwrap_err(), offline);
    assert_eq!(fake.asked.lock().unwrap().len(), 3);
    let (read, _, fake) = fetch(Fake::default());
    assert_eq!(read.unwrap_err(), Halt::Refused(NOT_FOUND.into()));
    assert_eq!(fake.asked.lock().unwrap().len(), 1);
}

/// An overloaded host is no failed try, and the shared gate learns how long to leave it alone.
#[test]
fn an_overloaded_host_is_waited_for() {
    let body = body(10);
    let busy = vec![Mishap::Status(429, Some(0)); 5];
    assert!(fetch(holding(&body, busy)).0.unwrap() == body);
    let (line, _) = line(holding(&body, vec![Mishap::Status(429, Some(600))]));
    let (stop, gate) = (AtomicBool::new(false), line.gate);
    let _feed = line.open(HOST, URL.into(), &Arc::default(), &stop);
    let deadline = Instant::now() + Duration::from_secs(10);
    while gate.claim(HOST, Instant::now()).is_ok() {
        assert!(Instant::now() < deadline, "the gate was not told");
        std::thread::yield_now();
    }
}

/// Half of one file and half of another would pass for a file.
#[test]
fn a_file_replaced_meanwhile_is_damaged() {
    struct Growing(Mutex<u64>);
    impl Web for Growing {
        fn ask(&self, _: &str, ask: Ask) -> Result<Answer, String> {
            let Ask::Range(from, to) = ask else { panic!() };
            let mut size = self.0.lock().unwrap();
            *size += 1;
            Ok(Answer {
                status: 206,
                retry_after_s: None,
                size: Some(*size),
                body: Box::new(std::io::repeat(7).take(to.min(*size - 1) - from + 1)),
            })
        }
        fn page(
            &self,
            _: TradeRoute,
            _: &str,
            _: (i64, i64),
            _: Option<TradeCursor>,
        ) -> Result<TradePage, FetchError> {
            unreachable!()
        }
    }
    let mut line = line(Fake::default()).0;
    line.web = Arc::new(Growing(Mutex::new(2 * RANGE)));
    let stop = AtomicBool::new(false);
    let mut feed = line.open(HOST, URL.into(), &Arc::default(), &stop);
    let error = std::io::copy(&mut feed, &mut std::io::sink()).unwrap_err();
    assert!(matches!(Halt::from(error), Halt::Damaged(_)));
}

/// A stop does not wait for a host that says nothing.
#[test]
fn a_stop_leaves_a_silent_host() {
    struct Silent(Mutex<Receiver<()>>);
    impl Web for Silent {
        fn ask(&self, _: &str, _: Ask) -> Result<Answer, String> {
            let _ = self.0.lock().unwrap().recv();
            Err("at last".into())
        }
        fn page(
            &self,
            _: TradeRoute,
            _: &str,
            _: (i64, i64),
            _: Option<TradeCursor>,
        ) -> Result<TradePage, FetchError> {
            unreachable!()
        }
    }
    let (_hold, silence) = std::sync::mpsc::channel();
    let mut line = line(Fake::default()).0;
    line.web = Arc::new(Silent(Mutex::new(silence)));
    let stop = AtomicBool::new(false);
    let mut feed = line.open(HOST, URL.into(), &Arc::default(), &stop);
    std::thread::scope(|scope| {
        let read = scope.spawn(move || feed.read(&mut [0; 8]).map_err(Halt::from));
        stop.store(true, Ordering::Relaxed);
        assert_eq!(read.join().unwrap(), Err(STOPPED));
    });
    let size = {
        let line = line.clone();
        aside(&stop, move |gone| line.size(HOST, URL, gone))
    };
    assert_eq!(size, Err(STOPPED));
}

/// Two files of one host at once: the one that comes does not hide the one that does not, the one
/// that does not says no address, and both leave the list when they are done.
#[test]
fn trouble_is_told_of_each_request_by_itself() {
    struct Half(Mutex<Receiver<()>>);
    impl Web for Half {
        fn ask(&self, url: &str, ask: Ask) -> Result<Answer, String> {
            if url.ends_with("bad") && self.0.lock().unwrap().try_recv().is_err() {
                return Err(format!("no line to {url}?key=1 (timeout)"));
            }
            assert!(matches!(ask, Ask::Size), "only sizes are asked for");
            Ok(Answer {
                status: 200,
                retry_after_s: None,
                size: Some(1),
                body: Box::new(std::io::empty()),
            })
        }
        fn page(
            &self,
            _: TradeRoute,
            _: &str,
            _: (i64, i64),
            _: Option<TradeCursor>,
        ) -> Result<TradePage, FetchError> {
            unreachable!()
        }
    }
    // Enough of them for the test to be done long before the last.
    static WAITS: [Duration; 100_000] = [Duration::from_millis(1); 100_000];
    let (mend, mended) = std::sync::mpsc::channel();
    let mut line = line(Fake::default()).0;
    line.web = Arc::new(Half(Mutex::new(mended)));
    line.waits = &WAITS;
    let gone = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let bad = scope.spawn(|| line.size(HOST, "https://archive.test/bad", &gone));
        let deadline = Instant::now() + Duration::from_secs(10);
        while line.troubles.now().is_empty() {
            assert!(Instant::now() < deadline, "the trouble was not told");
            std::thread::yield_now();
        }
        assert_eq!(
            line.size(HOST, "https://archive.test/good", &gone),
            Ok(Some(1))
        );
        let told = Trouble {
            host: HOST,
            why: "no line to (timeout)".into(),
            is_put_off: false,
        };
        assert_eq!(line.troubles.now(), [told]);
        mend.send(()).unwrap();
        assert_eq!(bad.join().unwrap(), Ok(Some(1)));
    });
    assert_eq!(line.troubles.now(), []);
}
