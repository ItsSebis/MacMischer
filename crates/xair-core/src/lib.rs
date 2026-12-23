//! X Air mixer state mirror + network connection.
//!
//! [`Mixer::connect`] spawns a network thread. The UI reads [`Mixer::state`] / [`Mixer::meters`]
//! every frame and writes through [`Mixer::set`] (optimistic: local state updates immediately).

mod conn;
mod discover;
mod state;

pub use conn::{Rediscover, Timing};
pub use discover::{discover, discover_report, Discovery};
pub use state::{Meters, MixerInfo, MixerState, Status};

use conn::Cmd;
use crossbeam_channel::Sender;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::JoinHandle;
use xair_proto::{Param, Value};

/// Lock helpers that ignore poisoning: a panic in the network thread (which restarts it) must not
/// take the UI down with it on the next lock.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
pub(crate) fn read<T>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(PoisonError::into_inner)
}
pub(crate) fn write<T>(l: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct Shared {
    /// Where the mixer is; changes when it is found again at a new address after an outage.
    pub addr: Mutex<SocketAddr>,
    pub state: RwLock<MixerState>,
    pub meters: Mutex<Meters>,
    pub status: Mutex<Status>,
    /// Incremented on every parameter change (cheap change detection for the UI).
    pub version: AtomicU64,
    /// Last value sent via `Mixer::set_rta_wanted` (to send commands only on change).
    rta_wanted: AtomicBool,
    repaint: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl Shared {
    pub fn repaint(&self) {
        if let Some(f) = lock(&self.repaint).as_ref() {
            f();
        }
    }
    pub fn bump(&self) {
        self.version.fetch_add(1, Ordering::Relaxed);
    }
}

/// Handle to one mixer connection. Dropping it stops the network thread.
pub struct Mixer {
    shared: Arc<Shared>,
    tx: Sender<Cmd>,
    thread: Option<JoinHandle<()>>,
}

impl Mixer {
    pub fn connect(addr: SocketAddr) -> Mixer {
        Self::connect_with(addr, Timing::default())
    }

    pub fn connect_with(addr: SocketAddr, timing: Timing) -> Mixer {
        Self::connect_opts(addr, timing, conn::broadcast_rediscover())
    }

    /// Like [`connect_with`](Self::connect_with), with a custom way to find the mixer again after
    /// it stopped answering (the default broadcasts `/xinfo` and matches name and model).
    pub fn connect_opts(addr: SocketAddr, timing: Timing, rediscover: Rediscover) -> Mixer {
        let shared = Arc::new(Shared {
            addr: Mutex::new(addr),
            state: RwLock::new(MixerState::default()),
            meters: Mutex::new(Meters::default()),
            status: Mutex::new(Status::Connecting),
            version: AtomicU64::new(0),
            rta_wanted: AtomicBool::new(false),
            repaint: Mutex::new(None),
        });
        let (tx, rx) = crossbeam_channel::unbounded();
        let sh = shared.clone();
        let thread = std::thread::Builder::new()
            .name("xair-conn".into())
            .spawn(move || conn::run(sh, rx, timing, rediscover))
            .expect("spawn network thread");
        Mixer { shared, tx, thread: Some(thread) }
    }

    /// The mixer's current address (it can change if the mixer reappears at a new IP).
    pub fn addr(&self) -> SocketAddr {
        *lock(&self.shared.addr)
    }

    /// Called from the network thread whenever something visible changed.
    pub fn set_repaint(&self, f: impl Fn() + Send + 'static) {
        *lock(&self.shared.repaint) = Some(Box::new(f));
    }

    pub fn state(&self) -> RwLockReadGuard<'_, MixerState> {
        read(&self.shared.state)
    }

    pub fn meters(&self) -> MutexGuard<'_, Meters> {
        lock(&self.shared.meters)
    }

    pub fn status(&self) -> Status {
        *lock(&self.shared.status)
    }

    pub fn version(&self) -> u64 {
        self.shared.version.load(Ordering::Relaxed)
    }

    /// Set a parameter: updates local state immediately, sends coalesced (latest wins).
    /// For stereo-linked strips the partner is updated too, solo included (the mixer mirrors
    /// linked faders/mutes itself but does not echo the partner change back to us).
    pub fn set(&self, p: Param, v: Value) {
        let mirror = {
            let mut st = write(&self.shared.state);
            st.values.insert(p, v.clone());
            let m = p.strip().and_then(|s| st.linked_partner(s)).and_then(|o| p.with_strip(o));
            if let Some(m) = m {
                st.values.insert(m, v.clone());
            }
            m
        };
        self.shared.bump();
        let _ = self.tx.send(Cmd::Set(p, v.clone()));
        if let Some(m) = mirror {
            let _ = self.tx.send(Cmd::Set(m, v));
        }
    }

    /// Send an arbitrary OSC message (e.g. `/-snap/load`).
    pub fn send_raw(&self, path: &str, args: Vec<Value>) {
        let _ = self.tx.send(Cmd::Raw(path.into(), args));
    }

    /// Subscribe to / unsubscribe from the RTA spectrum (`/meters/4`). Off by default: not
    /// subscribed unless wanted. Turning it off sends no unsubscribe; renewals just stop, so the
    /// mixer stops streaming when the subscription lapses (~10 s) and the client discards the
    /// data meanwhile. Cheap to call every frame.
    pub fn set_rta_wanted(&self, on: bool) {
        if self.shared.rta_wanted.swap(on, Ordering::Relaxed) != on {
            let _ = self.tx.send(Cmd::Rta(on));
        }
    }

    /// Re-read the full state (e.g. after a snapshot recall).
    pub fn resync(&self) {
        let _ = self.tx.send(Cmd::Resync);
    }

    /// Recall a snapshot (1..64) and re-read state.
    pub fn load_snapshot(&self, index: u8) {
        self.send_raw("/-snap/load", vec![Value::Int(index as i32)]);
        self.resync();
    }

    /// Save the current mix into snapshot slot (1..64).
    pub fn save_snapshot(&self, index: u8) {
        self.send_raw("/-snap/save", vec![Value::Int(index as i32)]);
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use xair_mock::MockMixer;
    use xair_proto::StripId;

    fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out waiting for {what}");
    }

    #[test]
    fn network_thread_restarts_after_a_panic() {
        let mock = MockMixer::start();
        let timing = Timing { hello_every: Duration::from_millis(100), ..Timing::default() };
        let mixer = Mixer::connect_with(mock.addr(), timing);
        wait_for("connected", || mixer.status() == Status::Connected);
        let _ = mixer.tx.send(Cmd::Crash);
        wait_for("lost after the crash", || mixer.status() == Status::Lost);
        wait_for("reconnected", || mixer.status() == Status::Connected);
        let p = Param::Fader(StripId::Ch(2));
        mixer.set(p, Value::Float(0.4));
        wait_for("set sent by the restarted thread", || mock.get(&p.path()) == Some(Value::Float(0.4)));
    }

    #[test]
    fn rta_comes_back_after_a_restart() {
        let mock = MockMixer::start();
        let timing = Timing { hello_every: Duration::from_millis(100), ..Timing::default() };
        let mixer = Mixer::connect_with(mock.addr(), timing);
        wait_for("connected", || mixer.status() == Status::Connected);
        mixer.set_rta_wanted(true);
        wait_for("rta", || mixer.meters().rta.len() == 100);
        let _ = mixer.tx.send(Cmd::Crash);
        wait_for("lost after the crash", || mixer.status() == Status::Lost);
        mixer.meters().rta_updated = None;
        wait_for("rta after the restart", || mixer.meters().rta_updated.is_some());
    }
}
