//! Short-lived administrator sessions with independent channels and idle retirement.

use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use russh::keys::{HashAlg, PrivateKey};

use crate::ssh::{Auth, Conn, Output, SecretOutput, Target};

/// Station use extends the login for two minutes, never for the terminal's whole lifetime.
const ADMIN_IDLE_WINDOW: Duration = Duration::from_secs(120);

/// Every input that selects the peer and authenticated administrator; no private key material.
#[derive(Clone, PartialEq, Eq)]
struct Identity {
    host: String,
    port: u16,
    user: String,
    key: String,
    pin: String,
}

/// A connection's expiry is measured from completion, so an active exchange cannot be retired.
struct Entry<K, C> {
    key: K,
    conn: Arc<C>,
    used: Instant,
}

/// Network-independent policy, with opening, exchange and time supplied by the caller.
struct Cache<K, C> {
    entries: Vec<Entry<K, C>>,
}

impl<K: PartialEq + Clone, C> Cache<K, C> {
    /// Start empty; no network or background work is needed to test the policy.
    fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Hand idle connections back to the caller for disconnect outside the lock.
    fn expire(&mut self, now: Instant) -> Vec<Entry<K, C>> {
        self.entries
            .extract_if(.., |entry| {
                Arc::strong_count(&entry.conn) == 1
                    && now.saturating_duration_since(entry.used) >= ADMIN_IDLE_WINDOW
            })
            .collect()
    }

    /// Locate a live slot or open it once, returning whether its connection was reused.
    fn connect(
        &mut self,
        key: &K,
        now: Instant,
        open: &mut impl FnMut() -> anyhow::Result<C>,
    ) -> anyhow::Result<(Arc<C>, bool)> {
        if let Some(entry) = self.entries.iter().find(|entry| &entry.key == key) {
            return Ok((Arc::clone(&entry.conn), true));
        }
        let conn = Arc::new(open()?);
        self.entries.push(Entry {
            key: key.clone(),
            conn: Arc::clone(&conn),
            used: now,
        });
        Ok((conn, false))
    }
}

/// Only opening a login and managing the idle list need the lock.
struct Shared<K = Identity, C = Conn> {
    cache: Mutex<Cache<K, C>>,
    wake: Condvar,
}

impl<K: PartialEq + Clone, C> Shared<K, C> {
    fn new() -> Self {
        Self {
            cache: Mutex::new(Cache::new()),
            wake: Condvar::new(),
        }
    }

    /// Retry only one failed exchange on a reused transport, never an entire station job.
    fn exchange<R>(
        &self,
        key: &K,
        mut now: impl FnMut() -> Instant,
        mut open: impl FnMut() -> anyhow::Result<C>,
        mut run: impl FnMut(&C) -> anyhow::Result<R>,
        transport: impl Fn(&anyhow::Error) -> bool,
    ) -> anyhow::Result<R> {
        let mut retried = false;
        loop {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            let at = now();
            let expired = cache.expire(at);
            let login = cache.connect(key, at, &mut open);
            drop(cache);
            drop(expired);

            let (conn, reused) = login?;
            let result = run(&conn);
            let lost = result.as_ref().is_err_and(&transport);
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            // A late failure on an old transport cannot evict a newer login.
            if let Some(index) = cache
                .entries
                .iter()
                .position(|entry| Arc::ptr_eq(&entry.conn, &conn))
            {
                if lost {
                    cache.entries.swap_remove(index);
                } else {
                    cache.entries[index].used = now();
                    drop(conn); // The cached connection can now be idle.
                }
                self.wake.notify_one();
            }
            if !lost || !reused || retried {
                return result;
            }
            retried = true;
        }
    }
}

/// Start one deadline-driven reaper; spawning failure refuses caching instead of leaking logins.
fn shared() -> anyhow::Result<&'static Arc<Shared>> {
    static SHARED: OnceLock<Result<Arc<Shared>, std::io::Error>> = OnceLock::new();
    SHARED
        .get_or_init(|| {
            let shared = Arc::new(Shared::new());
            let worker = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("station-ssh-idle".into())
                .spawn(move || {
                    let mut cache = worker.cache.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        let expired = cache.expire(Instant::now());
                        if !expired.is_empty() {
                            drop(cache);
                            drop(expired);
                            cache = worker.cache.lock().unwrap_or_else(|e| e.into_inner());
                            continue;
                        }
                        cache = match cache
                            .entries
                            .iter()
                            .filter(|entry| Arc::strong_count(&entry.conn) == 1)
                            .map(|entry| entry.used + ADMIN_IDLE_WINDOW)
                            .min()
                        {
                            Some(deadline) => {
                                worker
                                    .wake
                                    .wait_timeout(
                                        cache,
                                        deadline.saturating_duration_since(Instant::now()),
                                    )
                                    .unwrap_or_else(|e| e.into_inner())
                                    .0
                            }
                            None => worker.wake.wait(cache).unwrap_or_else(|e| e.into_inner()),
                        };
                    }
                })?;
            Ok(shared)
        })
        .as_ref()
        .map_err(|e| anyhow::anyhow!("station SSH idle worker: {e}"))
}

/// A station login identity, rather than ownership of a connection that could stay open forever.
pub struct AdminConn {
    target: Target,
    identity: Identity,
    app: PrivateKey,
    shared: Arc<Shared>,
}

impl AdminConn {
    /// Establish or reuse the full pinned login; all future exchanges use the same cache policy.
    pub(super) fn open(
        target: &Target,
        user: &str,
        app: PrivateKey,
        pin: &str,
    ) -> anyhow::Result<Self> {
        let conn = Self {
            target: target.clone(),
            identity: Identity {
                host: target.host.clone(),
                port: target.port,
                user: user.to_owned(),
                key: app.public_key().fingerprint(HashAlg::Sha256).to_string(),
                pin: pin.to_owned(),
            },
            app,
            shared: Arc::clone(shared()?),
        };
        conn.exchange(|_| Ok(()))?;
        Ok(conn)
    }

    /// Open with the same host-key verification and authentication errors as the uncached path.
    fn fresh(&self) -> anyhow::Result<Conn> {
        Ok(Conn::open(
            &self.target,
            &Auth::Key {
                user: &self.identity.user,
                key: &self.app,
            },
            &self.identity.pin,
        )?)
    }

    /// Run on an independent channel of this identity’s shared connection.
    fn exchange<R>(&self, run: impl FnMut(&Conn) -> anyhow::Result<R>) -> anyhow::Result<R> {
        self.shared.exchange(
            &self.identity,
            Instant::now,
            || self.fresh(),
            run,
            |e| e.downcast_ref::<crate::ssh::TransportLost>().is_some(),
        )
    }

    /// The administrator selected when this station operation began.
    pub fn user(&self) -> &str {
        &self.identity.user
    }

    /// The mandatory peer pin, already verified when the cache entry was opened.
    pub fn fingerprint(&self) -> &str {
        &self.identity.pin
    }

    /// Run one command; a completed reply is returned without any retry of its operation.
    pub fn run(&self, command: &str, stdin: &[u8], timeout: Duration) -> anyhow::Result<Output> {
        let mut out = self.run_secret(command, stdin, timeout)?;
        Ok(Output {
            status: out.status,
            stdout: std::mem::take(&mut *out.stdout),
            stderr: std::mem::take(&mut *out.stderr),
        })
    }

    /// Keep credential output zeroizing through both the first exchange and its possible retry.
    pub fn run_secret(
        &self,
        command: &str,
        stdin: &[u8],
        timeout: Duration,
    ) -> anyhow::Result<SecretOutput> {
        self.exchange(|conn| conn.run_secret_reusable(command, stdin, timeout))
    }
}

#[cfg(test)]
mod tests;
