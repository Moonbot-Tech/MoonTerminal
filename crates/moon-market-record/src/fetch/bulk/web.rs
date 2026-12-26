//! Requests to the archives: when one is repeated, when it is given up, and how a file becomes a
//! stream.

use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use super::BulkError;
use crate::fetch::archive::transport::ReadTimeout;
use crate::fetch::gate::{ReplayGate, parse_u32_header};
use crate::fetch::rest::{self, FetchError, TradeCursor, TradePage};
use crate::fetch::venue_caps::TradeRoute;

/// Bytes asked for in one request.
const RANGE: u64 = 8 << 20;
/// Bytes handed from the connection to the reader at a time, and how many of those may wait.
const BLOCK: usize = 256 << 10;
const BLOCKS: usize = 16;
/// How often a wait looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(100);

/// The waits between the tries of a request that did not go through, about five minutes in all: a
/// router that restarts is not worth stopping a night's work for.
const WAITS: &[Duration] = &[
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(60),
    Duration::from_secs(120),
];

/// Why something was not brought to its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Halt {
    /// The whole work ends here.
    End(BulkError),
    /// This file is not there or not given.
    Refused(String),
    /// This file is not what it should be.
    Damaged(String),
}

impl std::fmt::Display for Halt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::End(error) => error.fmt(f),
            Self::Refused(text) | Self::Damaged(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for Halt {}

impl From<std::io::Error> for Halt {
    /// An error met while unpacking: the reason the stream ended early, or the file's own fault.
    fn from(error: std::io::Error) -> Self {
        error
            .downcast::<Halt>()
            .unwrap_or_else(|error| Halt::Damaged(error.to_string()))
    }
}

pub(super) const STOPPED: Halt = Halt::End(BulkError::Stopped);

/// What is asked of an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ask {
    /// Its size alone.
    Size,
    /// All of it.
    Whole,
    /// The bytes from the first to the second, both included.
    Range(u64, u64),
}

/// An answer whose body is still to be read.
pub(super) struct Answer {
    pub status: u16,
    pub retry_after_s: Option<u32>,
    /// The size of the file: of the body, or of the whole a range was cut from.
    pub size: Option<u64>,
    pub body: Box<dyn Read + Send>,
}

/// The network, so that tests can stand in for it.
pub(super) trait Web: Send + Sync {
    /// Ask an archive; an error is a connection that did not work.
    fn ask(&self, url: &str, ask: Ask) -> Result<Answer, String>;
    /// Ask the exchange for a page of trades.
    fn page(
        &self,
        route: TradeRoute,
        market: &str,
        span: (i64, i64),
        cursor: Option<TradeCursor>,
    ) -> Result<TradePage, FetchError>;
}

/// The real network.
struct Live {
    files: ureq::Agent,
    pages: ureq::Agent,
}

impl Web for Live {
    fn ask(&self, url: &str, ask: Ask) -> Result<Answer, String> {
        let request = match ask {
            Ask::Size => self.files.head(url).header("Accept-Encoding", "identity"),
            Ask::Whole => self.files.get(url),
            Ask::Range(from, to) => (self.files.get(url))
                .header("Accept-Encoding", "identity")
                .header("Range", format!("bytes={from}-{to}")),
        };
        let response = request.call().map_err(|error| error.to_string())?;
        let header = |name: &str| response.headers().get(name).and_then(|v| v.to_str().ok());
        let size = match ask {
            Ask::Range(..) => header("content-range").and_then(|v| v.rsplit('/').next()),
            _ => header("content-length"),
        };
        Ok(Answer {
            status: response.status().as_u16(),
            retry_after_s: parse_u32_header(header("retry-after")),
            size: size.and_then(|size| size.parse().ok()),
            body: Box::new(response.into_body().into_reader()),
        })
    }

    fn page(
        &self,
        route: TradeRoute,
        market: &str,
        (from, to): (i64, i64),
        cursor: Option<TradeCursor>,
    ) -> Result<TradePage, FetchError> {
        rest::fetch_trades(&self.pages, route, market, from, to, cursor)
    }
}

/// A request that does not go through and is being repeated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trouble {
    pub host: &'static str,
    /// What became of its last try, no address in it.
    pub why: String,
    /// The host answers, and has asked to be left alone for a while.
    pub is_put_off: bool,
}

/// The requests in trouble. Each is kept by whoever repeats it and leaves the list with the first
/// thing that comes through for it, whatever comes through for others meanwhile.
#[derive(Clone, Default)]
pub(super) struct Troubles(Arc<Mutex<Vec<Weak<Trouble>>>>);

impl Troubles {
    /// List a request for as long as the answer is kept.
    pub fn note(&self, host: &'static str, why: &str) -> Arc<Trouble> {
        self.list(Trouble {
            host,
            why: plain(why),
            is_put_off: false,
        })
    }

    /// [`Self::note`] for one the host has put off.
    pub fn put_off(&self, host: &'static str) -> Arc<Trouble> {
        self.list(Trouble {
            host,
            why: "HTTP 429".into(),
            is_put_off: true,
        })
    }

    fn list(&self, trouble: Trouble) -> Arc<Trouble> {
        let trouble = Arc::new(trouble);
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|of| of.strong_count() > 0);
        all.push(Arc::downgrade(&trouble));
        trouble
    }

    /// Those listed now, the longest ones first.
    pub fn now(&self) -> Vec<Trouble> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let held = all.iter().filter_map(Weak::upgrade);
        held.map(|trouble| (*trouble).clone()).collect()
    }
}

/// An error without the addresses in it.
pub(super) fn plain(why: &str) -> String {
    let words = why.split_whitespace();
    let words = words.filter(|word| !word.contains(['/', '?']));
    words.collect::<Vec<_>>().join(" ")
}

/// The network with its manners: the shared gate and the patience of [`WAITS`].
#[derive(Clone)]
pub(super) struct Line {
    pub web: Arc<dyn Web>,
    pub gate: &'static ReplayGate,
    pub waits: &'static [Duration],
    /// Pages a slice of time asked of the exchange may take, see [`super::pages`].
    pub pages: usize,
    pub troubles: Troubles,
}

impl Line {
    /// The real network behind `gate`.
    pub fn live(gate: &'static ReplayGate) -> Self {
        use ureq::unversioned::resolver::DefaultResolver;
        use ureq::unversioned::transport::{Connector, DefaultConnector};
        let files = ureq::Agent::with_parts(
            ureq::Agent::config_builder()
                .timeout_connect(Some(Duration::from_secs(30)))
                .https_only(true)
                .http_status_as_error(false)
                .max_idle_connections(2 * super::PLANNERS)
                .max_idle_connections_per_host(super::PLANNERS)
                .build(),
            DefaultConnector::default().chain(ReadTimeout),
            DefaultResolver::default(),
        );
        let pages = rest::agent();
        Self {
            web: Arc::new(Live { files, pages }),
            gate,
            waits: WAITS,
            pages: super::pages::PAGES,
            troubles: Troubles::default(),
        }
    }

    /// Ask until there is an answer, a refusal, or no patience left. An overloaded host says how
    /// long to leave it alone, and the gate keeps everybody to it; that is no failed try.
    fn ask(
        &self,
        host: &'static str,
        url: &str,
        ask: Ask,
        tries: &mut Tries,
        gone: &AtomicBool,
    ) -> Result<Answer, Halt> {
        loop {
            self.wait_turn(host, gone, &mut tries.told)?;
            let asked_at = Instant::now();
            let failed = match self.web.ask(url, ask) {
                Ok(answer) => match answer.status {
                    200 if !matches!(ask, Ask::Range(..)) => {
                        self.gate.clear(host, asked_at);
                        return Ok(answer);
                    }
                    206 => {
                        self.gate.clear(host, asked_at);
                        return Ok(answer);
                    }
                    418 | 429 => {
                        tries.told = Some(self.troubles.put_off(host));
                        let now = Instant::now();
                        match answer.retry_after_s {
                            Some(seconds) => self.gate.honour_retry_after(host, now, seconds),
                            None => self.gate.refuse(host, now),
                        }
                        // A host may say to come back at once and mean nothing by it.
                        nap(self.waits.first().copied().unwrap_or(LOOK), gone)?;
                        continue;
                    }
                    status @ (200..=407 | 409..=499) => {
                        return Err(Halt::Refused(format!("HTTP {status}")));
                    }
                    status => format!("HTTP {status}"),
                },
                Err(error) => error,
            };
            tries.failed(self, host, &failed, gone)?;
        }
    }

    /// Wait out what the host has been refused for.
    ///
    /// Args:
    ///     told: The request's place among those in trouble, where it has one already.
    pub fn wait_turn(
        &self,
        host: &'static str,
        gone: &AtomicBool,
        told: &mut Option<Arc<Trouble>>,
    ) -> Result<(), Halt> {
        while self.gate.claim(host, Instant::now()).is_err() {
            told.get_or_insert_with(|| self.troubles.put_off(host));
            nap(LOOK, gone)?;
        }
        Ok(())
    }

    /// The size of a file, `None` where there is no such file. A size the host does not say is an
    /// error: every archive says it.
    pub fn size(
        &self,
        host: &'static str,
        url: &str,
        gone: &AtomicBool,
    ) -> Result<Option<u64>, Halt> {
        match self.ask(host, url, Ask::Size, &mut Tries::default(), gone) {
            Ok(mut answer) => {
                spent(&mut *answer.body);
                let size = answer.size.map(Some);
                size.ok_or_else(|| Halt::Damaged("no size".into()))
            }
            Err(Halt::Refused(text)) if text == NOT_FOUND => Ok(None),
            Err(halt) => Err(halt),
        }
    }

    /// A small text, `None` where there is none.
    pub fn text(
        &self,
        host: &'static str,
        url: &str,
        gone: &AtomicBool,
    ) -> Result<Option<String>, Halt> {
        let mut tries = Tries::default();
        loop {
            let answer = match self.ask(host, url, Ask::Whole, &mut tries, gone) {
                Err(Halt::Refused(text)) if text == NOT_FOUND => return Ok(None),
                answer => answer?,
            };
            let mut text = String::new();
            match answer.body.take(RANGE).read_to_string(&mut text) {
                Ok(_) => return Ok(Some(text)),
                Err(error) => tries.failed(self, host, &error.to_string(), gone)?,
            }
        }
    }

    /// Open a file as a stream. A thread of its own keeps the connection, so that a stop is not
    /// held up by a silent host: the thread is left behind and ends with its request.
    pub fn open<'a>(
        &self,
        host: &'static str,
        url: String,
        received: &Arc<AtomicU64>,
        stop: &'a AtomicBool,
    ) -> Feed<'a> {
        let (send, blocks) = sync_channel(BLOCKS);
        let gone = Arc::new(AtomicBool::new(false));
        let (line, flag, received) = (self.clone(), gone.clone(), received.clone());
        std::thread::spawn(move || {
            if let Err(halt) = line.pump(host, &url, &received, &flag, &send) {
                let _ = send.send(Err(halt));
            }
        });
        Feed {
            blocks,
            block: Vec::new(),
            at: 0,
            gone,
            stop,
        }
    }

    /// Bring a file over range by range; a range cut short goes on from the byte it broke off at.
    fn pump(
        &self,
        host: &'static str,
        url: &str,
        received: &AtomicU64,
        gone: &AtomicBool,
        send: &SyncSender<Result<Vec<u8>, Halt>>,
    ) -> Result<(), Halt> {
        let (mut at, mut size, mut tries) = (0, None, Tries::default());
        while size.is_none_or(|size| at < size) {
            let answer = self.ask(host, url, Ask::Range(at, at + RANGE - 1), &mut tries, gone)?;
            let told = answer.size.ok_or_else(|| Halt::Damaged("no size".into()))?;
            if *size.get_or_insert(told) != told {
                return Err(Halt::Damaged("the file was replaced meanwhile".into()));
            }
            let end = (at + RANGE).min(told);
            let mut body = answer.body;
            while at < end {
                let mut block = vec![0; BLOCK.min((end - at) as usize)];
                let (mut filled, mut failed) = (0, None);
                while filled < block.len() && failed.is_none() {
                    match body.read(&mut block[filled..]) {
                        Ok(0) => failed = Some("the answer was cut short".into()),
                        Ok(count) => {
                            filled += count;
                            tries.told = None;
                            received.fetch_add(count as u64, Ordering::Relaxed);
                        }
                        Err(error) => failed = Some(error.to_string()),
                    }
                    if gone.load(Ordering::Relaxed) {
                        return Err(STOPPED);
                    }
                }
                if filled > 0 {
                    block.truncate(filled);
                    at += filled as u64;
                    tries = Tries::default();
                    send.send(Ok(block)).map_err(|_| STOPPED)?;
                }
                if let Some(failed) = failed {
                    tries.failed(self, host, &failed, gone)?;
                    break;
                }
            }
            spent(&mut *body);
        }
        Ok(())
    }
}

/// Read an answer past its last byte, where there should be nothing: only then does its connection
/// go back to the others for the next request, which else begins with a new handshake.
fn spent(body: &mut dyn Read) {
    let _ = body.read(&mut [0]);
}

/// How [`Line::ask`] words a file that is not there.
pub(super) const NOT_FOUND: &str = "HTTP 404";

/// How often a request has failed since something last came through.
#[derive(Default)]
struct Tries {
    failed: usize,
    /// Its place among those in trouble.
    told: Option<Arc<Trouble>>,
}

impl Tries {
    /// Count one more and wait before the next, or give up.
    fn failed(
        &mut self,
        line: &Line,
        host: &'static str,
        why: &str,
        gone: &AtomicBool,
    ) -> Result<(), Halt> {
        self.told = Some(line.troubles.note(host, why));
        let Some(&wait) = line.waits.get(self.failed) else {
            return Err(Halt::End(BulkError::Offline(plain(why))));
        };
        log::debug!("bulk archive: {why}, again in {wait:?}");
        self.failed += 1;
        nap(wait, gone)
    }
}

/// Sleep, unless it is no longer wanted.
pub(super) fn nap(time: Duration, gone: &AtomicBool) -> Result<(), Halt> {
    let until = Instant::now() + time;
    loop {
        if gone.load(Ordering::Relaxed) {
            return Err(STOPPED);
        }
        match until.saturating_duration_since(Instant::now()) {
            Duration::ZERO => return Ok(()),
            left => std::thread::sleep(left.min(LOOK)),
        }
    }
}

/// Do something that may wait on the network on a thread of its own, and leave it behind on a stop.
/// The job is told so by the flag it is given.
pub(super) fn aside<T: Send + 'static>(
    stop: &AtomicBool,
    job: impl FnOnce(&AtomicBool) -> Result<T, Halt> + Send + 'static,
) -> Result<T, Halt> {
    let (send, answer) = sync_channel(1);
    let gone = Arc::new(AtomicBool::new(false));
    let flag = gone.clone();
    std::thread::spawn(move || {
        let _ = send.send(job(&flag));
    });
    let answer = until_stopped(&answer, stop);
    gone.store(true, Ordering::Relaxed);
    match answer? {
        Some(answer) => answer,
        None => Err(Halt::End(BulkError::Offline("the request failed".into()))),
    }
}

/// The next message, or `None` when no more will come.
fn until_stopped<T>(from: &Receiver<T>, stop: &AtomicBool) -> Result<Option<T>, Halt> {
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(STOPPED);
        }
        match from.recv_timeout(LOOK) {
            Ok(message) => return Ok(Some(message)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
        }
    }
}

/// A file of the archive as it comes.
pub(super) struct Feed<'a> {
    blocks: Receiver<Result<Vec<u8>, Halt>>,
    block: Vec<u8>,
    at: usize,
    gone: Arc<AtomicBool>,
    stop: &'a AtomicBool,
}

impl Read for Feed<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.at == self.block.len() {
            let next = until_stopped(&self.blocks, self.stop).and_then(Option::transpose);
            match next.map_err(std::io::Error::other)? {
                Some(block) => (self.block, self.at) = (block, 0),
                None => return Ok(0),
            }
        }
        let count = out.len().min(self.block.len() - self.at);
        out[..count].copy_from_slice(&self.block[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

impl Drop for Feed<'_> {
    /// Let the connection's thread go.
    fn drop(&mut self) {
        self.gone.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests;
