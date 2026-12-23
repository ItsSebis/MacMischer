//! Network thread: discovery handshake, full sync, keepalives, coalesced sends, reconnect.
//!
//! Recovery from outages: when the mixer stops answering, the socket is reopened (a socket can go
//! bad across sleep or network changes) and, while it stays silent, the mixer is searched for again
//! by name in case it came back at a new address. If the thread panics it is restarted.

use crate::state::{MixerInfo, Status};
use crate::{lock, write, Shared};
use crossbeam_channel::{Receiver, RecvTimeoutError, TryRecvError};
use rosc::{OscMessage, OscType};
use std::collections::HashMap;
use std::net::{SocketAddr, UdpSocket};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use xair_proto::{meters, osc, Param, Value};

pub(crate) enum Cmd {
    Set(Param, Value),
    Raw(String, Vec<Value>),
    Resync,
    Rta(bool),
    Shutdown,
    /// Make the network thread panic (tests of the restart path).
    #[cfg(test)]
    Crash,
}

/// Finds a mixer again after it stopped answering: gets its last known info and address, returns
/// where it is now. Called on a helper thread, so it may block (e.g. for a broadcast round).
pub type Rediscover = Arc<dyn Fn(&MixerInfo, SocketAddr) -> Option<SocketAddr> + Send + Sync>;

/// Default [`Rediscover`]: broadcast `/xinfo` (and probe the last address) and take the mixer with
/// the same name and model. Unnamed mixers are not matched, as they cannot be told apart.
pub(crate) fn broadcast_rediscover() -> Rediscover {
    Arc::new(|info: &MixerInfo, last: SocketAddr| {
        if info.name.is_empty() {
            return None;
        }
        crate::discover(&[last.ip()], Duration::from_millis(800))
            .into_iter()
            .find(|(_, i)| i.name == info.name && i.model == info.model)
            .map(|(a, _)| a)
    })
}

/// Pause before restarting after a crash or a failed socket bind.
const RESTART_DELAY: Duration = Duration::from_secs(1);
/// How long the network thread waits when the socket had nothing to read.
const IDLE_WAIT: Duration = Duration::from_millis(5);

/// Tunables (overridable in tests).
#[derive(Debug, Clone)]
pub struct Timing {
    pub keepalive: Duration,
    pub flush: Duration,
    pub lost_after: Duration,
    pub hello_every: Duration,
    /// Re-query an unanswered param after this long (max 3 retries).
    pub sync_retry: Duration,
    /// Max queries in flight during sync.
    pub sync_window: usize,
    /// While the mixer stays silent: reopen the socket and search for it again this often.
    pub rediscover_every: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            keepalive: Duration::from_secs(8),
            flush: Duration::from_millis(15),
            lost_after: Duration::from_secs(3),
            hello_every: Duration::from_secs(1),
            sync_retry: Duration::from_millis(250),
            sync_window: 24,
            rediscover_every: Duration::from_secs(5),
        }
    }
}

struct Conn {
    sock: UdpSocket,
    to: SocketAddr,
    shared: Arc<Shared>,
    timing: Timing,
    connected: bool,
    last_rx: Instant,
    last_hello: Option<Instant>,
    last_keepalive: Option<Instant>,
    last_flush: Instant,
    pending: HashMap<Param, Value>,
    /// Params still to query, and those queried but not yet answered.
    sync_queue: Vec<Param>,
    /// In flight: param -> (last sent, retries).
    sync_waiting: HashMap<Param, (Instant, u32)>,
    sync_total: usize,
    rta_wanted: bool,
    /// Last `/meters/4` subscribe; repeated until RTA blobs arrive (one lost datagram must not
    /// leave the RTA blank until the next keepalive).
    last_rta_sub: Option<Instant>,
    rediscover: Rediscover,
    /// Last socket reopen / search while the mixer is silent.
    last_recover: Option<Instant>,
    /// A search running on a helper thread.
    searching: Option<Receiver<Option<SocketAddr>>>,
}

enum Exit {
    Shutdown,
    Restart,
}

/// Network thread body: runs the connection, restarting it after a panic or a failed bind.
pub(crate) fn run(shared: Arc<Shared>, rx: Receiver<Cmd>, timing: Timing, rediscover: Rediscover) {
    loop {
        let once = catch_unwind(AssertUnwindSafe(|| run_once(&shared, &rx, &timing, &rediscover)));
        match once {
            Ok(Exit::Shutdown) => return,
            Ok(Exit::Restart) => {}
            Err(_) => {
                tracing::error!("network thread crashed; restarting");
                let was_connected = crate::read(&shared.state).info.is_some();
                *lock(&shared.status) = if was_connected { Status::Lost } else { Status::Connecting };
                shared.repaint();
            }
        }
        // Commands arriving during the pause are dropped; a full sync follows the reconnect.
        match rx.recv_timeout(RESTART_DELAY) {
            Ok(Cmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => return,
            _ => {}
        }
    }
}

fn bind() -> Option<UdpSocket> {
    match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => {
            // Non-blocking reads, not a read timeout: on Windows a timed-out recv_from now and
            // then swallows a datagram that arrives just then (#21).
            let _ = s.set_nonblocking(true);
            Some(s)
        }
        Err(e) => {
            tracing::error!("bind failed: {e}");
            None
        }
    }
}

fn run_once(shared: &Arc<Shared>, rx: &Receiver<Cmd>, timing: &Timing, rediscover: &Rediscover) -> Exit {
    let Some(sock) = bind() else { return Exit::Restart };
    let to = *lock(&shared.addr);
    let shared = shared.clone();
    // Survives a restart: the UI only sends `Cmd::Rta` on change.
    let rta_wanted = shared.rta_wanted.load(Ordering::Relaxed);
    let now = Instant::now();
    let mut c = Conn {
        sock,
        to,
        shared,
        timing: timing.clone(),
        connected: false,
        last_rx: now,
        last_hello: None,
        last_keepalive: None,
        last_flush: now,
        pending: HashMap::new(),
        sync_queue: Vec::new(),
        sync_waiting: HashMap::new(),
        sync_total: 0,
        rta_wanted,
        last_rta_sub: None,
        rediscover: rediscover.clone(),
        last_recover: None,
        searching: None,
    };
    // After a restart, keep showing "lost" rather than a fresh "connecting".
    if crate::read(&c.shared.state).info.is_none() {
        c.set_status(Status::Connecting);
    }
    let mut buf = vec![0u8; 8192];
    loop {
        loop {
            match rx.try_recv() {
                Ok(Cmd::Set(p, v)) => {
                    c.pending.insert(p, v);
                }
                Ok(Cmd::Raw(path, args)) => {
                    let args = args.iter().map(osc::to_osc).collect();
                    c.send(&osc::encode(&path, args));
                }
                Ok(Cmd::Resync) => c.start_sync(),
                Ok(Cmd::Rta(on)) => c.set_rta(on),
                Ok(Cmd::Shutdown) | Err(TryRecvError::Disconnected) => return Exit::Shutdown,
                #[cfg(test)]
                Ok(Cmd::Crash) => panic!("test crash"),
                Err(TryRecvError::Empty) => break,
            }
        }
        // Drain the socket; when it was empty, wait a little before the next round.
        let mut got = false;
        while let Ok((n, _)) = c.sock.recv_from(&mut buf) {
            got = true;
            for m in osc::decode(&buf[..n]) {
                c.handle(m);
            }
        }
        if !got {
            std::thread::sleep(IDLE_WAIT);
        }
        c.tick();
    }
}

impl Conn {
    fn send(&self, bytes: &[u8]) {
        if let Err(e) = self.sock.send_to(bytes, self.to) {
            tracing::debug!("send failed: {e}");
        }
    }

    fn subscribe(&self, bank: &str) {
        self.send(&osc::encode("/meters", vec![OscType::String(format!("/meters/{bank}"))]));
    }

    fn subscribe_rta(&mut self, now: Instant) {
        self.subscribe("4");
        self.last_rta_sub = Some(now);
    }

    fn set_rta(&mut self, on: bool) {
        self.rta_wanted = on;
        if on {
            if self.connected {
                self.subscribe_rta(Instant::now());
            }
        } else {
            let mut mt = lock(&self.shared.meters);
            mt.rta.clear();
            mt.rta_updated = None;
        }
    }

    fn set_status(&self, s: Status) {
        *lock(&self.shared.status) = s;
        self.shared.repaint();
    }

    fn start_sync(&mut self) {
        self.sync_queue = Param::sync_set();
        self.sync_queue.reverse(); // pop from the end in console order
        self.sync_total = self.sync_queue.len();
        self.sync_waiting.clear();
        self.set_status(Status::Syncing { done: 0, total: self.sync_total });
    }

    fn handle(&mut self, m: OscMessage) {
        self.last_rx = Instant::now();
        if !self.connected {
            if m.addr == "/xinfo" {
                let s = |i: usize| match m.args.get(i) {
                    Some(OscType::String(s)) => s.clone(),
                    _ => String::new(),
                };
                let info = MixerInfo { ip: s(0), name: s(1), model: s(2), firmware: s(3) };
                tracing::info!("connected to {} ({} fw {})", info.name, info.model, info.firmware);
                write(&self.shared.state).info = Some(info);
                self.connected = true;
                self.last_keepalive = None;
                self.searching = None; // a search still running is moot now
                self.start_sync();
            }
            return;
        }
        if let Some(n) = m.addr.strip_prefix("/meters/") {
            if let Some(OscType::Blob(b)) = m.args.first() {
                if n == "4" {
                    // Ignore stragglers after the RTA was switched off.
                    if self.rta_wanted {
                        if let Some(vals) = meters::parse_rta(b) {
                            let mut mt = lock(&self.shared.meters);
                            mt.rta = vals;
                            mt.rta_updated = Some(Instant::now());
                            drop(mt);
                            self.shared.repaint();
                        }
                    }
                } else if let Some(vals) = meters::parse(b) {
                    let mut mt = lock(&self.shared.meters);
                    match n {
                        "1" => mt.m1 = vals,
                        "2" => mt.m2 = vals,
                        _ => {}
                    }
                    mt.updated = Some(Instant::now());
                    drop(mt);
                    self.shared.repaint();
                }
            }
            return;
        }
        if let Some((p, v)) = osc::as_param_update(&m) {
            let was_waiting = self.sync_waiting.remove(&p).is_some();
            // Don't let a stale reply overwrite a local change still queued for sending.
            if !self.pending.contains_key(&p) {
                write(&self.shared.state).values.insert(p, v);
                self.shared.bump();
            }
            if was_waiting {
                self.update_sync_status();
            }
            self.shared.repaint();
        }
    }

    fn update_sync_status(&mut self) {
        if self.sync_total == 0 {
            return;
        }
        if self.sync_queue.is_empty() && self.sync_waiting.is_empty() {
            self.sync_total = 0;
            self.set_status(Status::Connected);
        } else {
            let done = self.sync_total - self.sync_queue.len() - self.sync_waiting.len();
            self.set_status(Status::Syncing { done, total: self.sync_total });
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if !self.connected {
            self.recover(now);
            if self.last_hello.is_none_or(|t| now - t >= self.timing.hello_every) {
                self.send(&osc::encode("/xinfo", vec![]));
                self.last_hello = Some(now);
            }
            return;
        }
        if now - self.last_rx > self.timing.lost_after {
            tracing::warn!("mixer stopped answering; reconnecting");
            self.connected = false;
            self.sync_total = 0;
            self.set_status(Status::Lost);
            self.reopen_socket();
            self.last_recover = Some(now);
            self.last_hello = None;
            return;
        }
        if self.last_keepalive.is_none_or(|t| now - t >= self.timing.keepalive) {
            self.send(&osc::encode("/xremote", vec![]));
            for m in ["1", "2"] {
                self.subscribe(m);
            }
            if self.rta_wanted {
                self.subscribe_rta(now);
            }
            self.last_keepalive = Some(now);
        } else if self.rta_wanted && self.last_rta_sub.is_none_or(|t| now - t >= self.timing.hello_every) {
            let flowing = lock(&self.shared.meters).rta_updated.is_some_and(|t| now - t < self.timing.hello_every);
            if flowing {
                self.last_rta_sub = Some(now); // just throttles this check
            } else {
                self.subscribe_rta(now);
            }
        }
        if !self.pending.is_empty() && now - self.last_flush >= self.timing.flush {
            for (p, v) in self.pending.drain() {
                let bytes = osc::encode_set(p, &v);
                if let Err(e) = self.sock.send_to(&bytes, self.to) {
                    tracing::debug!("send failed: {e}");
                }
            }
            self.last_flush = now;
        }
        if self.sync_total > 0 {
            self.sync_step(now);
        }
    }

    /// Replace the socket with a fresh one (the old one may be stuck after sleep or a network change).
    fn reopen_socket(&mut self) {
        if let Some(s) = bind() {
            self.sock = s;
        }
    }

    /// While a mixer we were connected to stays silent: every `rediscover_every`, reopen the socket
    /// and search for the mixer again; if it answers from another address, switch to it.
    fn recover(&mut self, now: Instant) {
        if let Some(rx) = &self.searching {
            match rx.try_recv() {
                Ok(found) => {
                    self.searching = None;
                    if let Some(a) = found.filter(|a| *a != self.to) {
                        tracing::info!("mixer found again at {a} (was {}); switching", self.to);
                        self.to = a;
                        *lock(&self.shared.addr) = a;
                        self.last_hello = None;
                        // Give the new address a full interval: reopening the socket now could
                        // drop its answer to the hello.
                        self.last_recover = Some(now);
                        self.shared.repaint();
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.searching = None,
            }
            return;
        }
        let Some(info) = crate::read(&self.shared.state).info.clone() else {
            return; // never connected: the address was picked explicitly, nothing to match against
        };
        if self.last_recover.is_some_and(|t| now - t < self.timing.rediscover_every) {
            return;
        }
        self.last_recover = Some(now);
        self.reopen_socket();
        let (tx, rx) = crossbeam_channel::bounded(1);
        let find = self.rediscover.clone();
        let last = self.to;
        let spawned = std::thread::Builder::new()
            .name("xair-rediscover".into())
            .spawn(move || {
                let _ = tx.send(find(&info, last));
            });
        if spawned.is_ok() {
            self.searching = Some(rx);
        }
    }

    /// Sliding-window sync: keep `sync_window` queries in flight, retry stragglers.
    fn sync_step(&mut self, now: Instant) {
        let mut gave_up = 0;
        let mut resend = Vec::new();
        self.sync_waiting.retain(|p, (sent, retries)| {
            if now - *sent < self.timing.sync_retry {
                return true;
            }
            if *retries >= 3 {
                gave_up += 1;
                return false;
            }
            *retries += 1;
            *sent = now;
            resend.push(*p);
            true
        });
        for p in resend {
            self.send(&osc::encode_query(p));
        }
        while self.sync_waiting.len() < self.timing.sync_window {
            let Some(p) = self.sync_queue.pop() else { break };
            self.send(&osc::encode_query(p));
            self.sync_waiting.insert(p, (now, 0));
        }
        if gave_up > 0 {
            tracing::warn!("{gave_up} params unanswered after retries");
            self.update_sync_status();
        }
    }
}
