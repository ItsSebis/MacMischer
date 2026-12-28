//! The Host: owns the mixer connection, the web remote and the Updates, on one thread. The admin
//! page talks to it only through [`Cmd`]s, so nothing else touches the remote or the settings.

use crate::config::{Paths, Settings};
use crate::update;
use macmischer_release::Release;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use xair_core::{Mixer, MixerInfo, Status};
use xair_proto::{SendTo, StripId};
use xair_remote::{Identity, Remote, RemoteStatus};

const TICK: Duration = Duration::from_millis(250);
const SEARCH_EVERY: Duration = Duration::from_secs(3);
/// Leave the network a moment to come up after boot before the first check.
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(30);
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

pub type Reply<T> = tokio::sync::oneshot::Sender<T>;

pub enum Cmd {
    /// Everything the admin page shows.
    Status(Reply<Value>),
    /// Apply and store new settings (the server ID and admin port are kept).
    Save(Box<Settings>, Reply<Result<(), String>>),
    CheckUpdate,
    InstallUpdate(Reply<Result<(), String>>),
    /// The service is being stopped.
    Quit,
}

/// Whether the Host keeps running. It stops when asked to, and after an Update is in place so
/// the service manager starts the new version.
#[derive(PartialEq)]
enum Flow {
    Go,
    Stop,
}

pub struct Host {
    paths: Paths,
    settings: Settings,
    remote: Remote,
    mixer: Option<Arc<Mixer>>,
    /// Overrides the configured mixer (`--mock`).
    fixed_mixer: Option<SocketAddr>,
    search: Option<Receiver<Vec<(SocketAddr, MixerInfo)>>>,
    next_search: Instant,
    /// True once a search came back empty (the admin page says so instead of "searching").
    nothing_found: bool,
    updates: Updates,
}

struct Updates {
    /// The program an Update replaces; None: Releases are announced only.
    exe: Option<PathBuf>,
    latest: Option<Release>,
    checked_at: Option<SystemTime>,
    next_check: Instant,
    error: Option<String>,
    job: Option<Receiver<Job>>,
    installing: bool,
    /// A version whose automatic install failed: not retried until a newer one appears.
    auto_failed: Option<String>,
}

enum Job {
    Checked(Result<Option<Release>, String>),
    Installed(Result<(), String>),
}

impl Host {
    pub fn new(paths: Paths, fixed_mixer: Option<SocketAddr>) -> Host {
        let mut settings = Settings::load(&paths.settings());
        if settings.server_id.is_empty() {
            settings.server_id = xair_remote::new_server_id();
        }
        let mut host = Host {
            paths,
            settings,
            remote: Remote::new(),
            mixer: None,
            fixed_mixer,
            search: None,
            next_search: Instant::now(),
            nothing_found: false,
            updates: Updates {
                exe: update::replaceable_exe(),
                latest: None,
                checked_at: None,
                next_check: Instant::now() + FIRST_CHECK_AFTER,
                error: None,
                job: None,
                installing: false,
                auto_failed: None,
            },
        };
        host.store();
        host.remote.set_announce(true);
        host.apply();
        host
    }

    pub fn admin_port(&self) -> u16 {
        self.settings.admin_port
    }

    /// Serve commands until an Update asks for a restart or the admin side is gone.
    pub fn run(mut self, rx: Receiver<Cmd>) {
        loop {
            let flow = match rx.recv_timeout(TICK) {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => Flow::Go,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            if flow == Flow::Stop || self.tick() == Flow::Stop {
                return;
            }
        }
    }

    fn handle(&mut self, cmd: Cmd) -> Flow {
        match cmd {
            Cmd::Status(reply) => {
                let _ = reply.send(self.status());
            }
            Cmd::Save(new, reply) => {
                let _ = reply.send(self.save(*new));
            }
            Cmd::CheckUpdate => self.start_check(),
            Cmd::InstallUpdate(reply) => {
                let _ = reply.send(self.start_install());
            }
            Cmd::Quit => return Flow::Stop,
        }
        Flow::Go
    }

    fn save(&mut self, new: Settings) -> Result<(), String> {
        let new = Settings { server_id: self.settings.server_id.clone(), admin_port: self.settings.admin_port, ..new };
        new.validate()?;
        let mixer_changed = new.mixer.trim() != self.settings.mixer.trim();
        self.settings = new;
        if mixer_changed {
            self.disconnect();
        }
        self.apply();
        self.store();
        Ok(())
    }

    fn store(&self) {
        if let Err(e) = self.settings.save(&self.paths.settings()) {
            tracing::warn!("cannot save settings: {e}");
        }
    }

    /// Hand the current settings to the remote.
    fn apply(&mut self) {
        let name = match self.settings.name.trim() {
            "" => xair_remote::default_instance_name(),
            n => n.to_string(),
        };
        self.remote.set_identity(Identity { id: self.settings.server_id.clone(), name });
        self.remote.configure(&self.settings.remote);
    }

    fn disconnect(&mut self) {
        self.mixer = None;
        self.search = None;
        self.nothing_found = false;
        self.next_search = Instant::now();
        self.remote.set_mixer(None);
    }

    fn connect(&mut self, addr: SocketAddr) {
        tracing::info!("connecting to the mixer at {addr}");
        let m = Arc::new(Mixer::connect(addr));
        self.remote.set_mixer(Some(m.clone()));
        self.mixer = Some(m);
    }

    fn tick(&mut self) -> Flow {
        self.keep_mixer();
        let flow = self.poll_updates();
        self.maybe_auto_install();
        flow
    }

    /// Connect to the configured mixer, or find one on the network. A connected mixer that drops
    /// out is found again by the connection itself.
    fn keep_mixer(&mut self) {
        if self.mixer.is_some() {
            return;
        }
        let configured = self.fixed_mixer.or_else(|| self.settings.mixer_addr().ok().flatten());
        if let Some(addr) = configured {
            return self.connect(addr);
        }
        if let Some(rx) = &self.search {
            match rx.try_recv() {
                Ok(found) => {
                    self.search = None;
                    self.nothing_found = found.is_empty();
                    if let Some((addr, info)) = found.into_iter().next() {
                        tracing::info!("found mixer {} ({})", info.name, info.model);
                        self.connect(addr);
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.search = None,
            }
            return;
        }
        if Instant::now() >= self.next_search {
            self.next_search = Instant::now() + SEARCH_EVERY;
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(xair_core::discover(&[], Duration::from_millis(1500)));
            });
            self.search = Some(rx);
        }
    }

    fn start_check(&mut self) {
        if self.updates.job.is_some() {
            return;
        }
        self.updates.next_check = Instant::now() + CHECK_EVERY;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(Job::Checked(update::check()));
        });
        self.updates.job = Some(rx);
    }

    fn start_install(&mut self) -> Result<(), String> {
        let u = &mut self.updates;
        if u.job.is_some() {
            return Err("An update check or install is already running".into());
        }
        let exe = u.exe.clone().ok_or("This installation cannot update itself; install the new version by hand")?;
        let asset = u.latest.as_ref().and_then(|r| r.asset.clone()).ok_or("No installable update")?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(Job::Installed(update::install(&asset, &exe, macmischer_release::download)));
        });
        u.job = Some(rx);
        u.installing = true;
        u.error = None;
        Ok(())
    }

    fn poll_updates(&mut self) -> Flow {
        if Instant::now() >= self.updates.next_check {
            self.start_check();
        }
        let u = &mut self.updates;
        let Some(rx) = &u.job else { return Flow::Go };
        let job = match rx.try_recv() {
            Ok(job) => job,
            Err(TryRecvError::Empty) => return Flow::Go,
            Err(TryRecvError::Disconnected) => {
                u.job = None;
                u.installing = false;
                return Flow::Go;
            }
        };
        u.job = None;
        match job {
            Job::Checked(found) => {
                u.checked_at = Some(SystemTime::now());
                match found {
                    Ok(latest) => {
                        u.latest = latest;
                        u.error = None;
                    }
                    Err(e) => u.error = Some(e),
                }
            }
            Job::Installed(Ok(())) => {
                tracing::info!("update installed; stopping so the service starts the new version");
                return Flow::Stop;
            }
            Job::Installed(Err(e)) => {
                tracing::warn!("update failed: {e}");
                u.installing = false;
                u.auto_failed = u.latest.as_ref().map(|r| r.version.clone());
                u.error = Some(e);
            }
        }
        Flow::Go
    }

    /// Install an available Update on our own, but never while someone is using the remote.
    fn maybe_auto_install(&mut self) {
        let u = &self.updates;
        let Some(latest) = &u.latest else { return };
        let wanted = self.settings.auto_update
            && u.exe.is_some()
            && latest.asset.is_some()
            && u.job.is_none()
            && u.auto_failed.as_deref() != Some(latest.version.as_str())
            && self.remote.clients() == 0;
        if wanted {
            tracing::info!("installing version {} automatically", latest.version);
            let _ = self.start_install();
        }
    }

    fn status(&self) -> Value {
        let state = self.mixer.as_ref().map(|m| m.state());
        let strip_name = |s: StripId| state.as_ref().map_or_else(|| s.to_string(), |st| st.name(s));
        let strips: Vec<Value> = StripId::all().into_iter().map(|s| json!({"id": s.short(), "name": strip_name(s)})).collect();
        let buses: Vec<Value> = SendTo::all()
            .map(|t| json!({"id": xair_remote::config::sendto_to_str(t), "name": strip_name(t.strip())}))
            .collect();
        let info = state.as_ref().and_then(|st| st.info.clone());
        drop(state);
        let u = &self.updates;
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "settings": self.settings,
            "mixer": {
                "status": self.mixer_status(),
                "name": info.as_ref().map(|i| i.name.clone()),
                "model": info.as_ref().map(|i| i.model.clone()),
                "address": self.mixer.as_ref().map(|m| m.addr().to_string()),
            },
            "remote": self.remote_status(),
            "strips": strips,
            "buses": buses,
            "update": {
                "can_install": u.exe.is_some(),
                "latest": u.latest.as_ref().map(|r| json!({
                    "version": r.version, "notes": r.notes, "url": r.url, "installable": r.asset.is_some(),
                })),
                "checked_at": u.checked_at.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs()),
                "checking": u.job.is_some() && !u.installing,
                "installing": u.installing,
                "error": u.error,
            },
        })
    }

    /// (text, level) where level is ok / warn / bad, for the admin page's status dot.
    fn mixer_status(&self) -> Value {
        let (text, level) = match self.mixer.as_ref().map(|m| m.status()) {
            Some(Status::Connected) => ("Connected".to_string(), "ok"),
            Some(Status::Syncing { done, total }) => (format!("Reading the mixer ({}%)", done * 100 / total.max(1)), "warn"),
            Some(Status::Connecting) => ("Connecting…".to_string(), "warn"),
            Some(Status::Lost) => ("Lost, reconnecting…".to_string(), "bad"),
            None if self.nothing_found => ("No mixer found on the network yet".to_string(), "bad"),
            None => ("Searching the network…".to_string(), "warn"),
        };
        json!({"text": text, "level": level})
    }

    fn remote_status(&self) -> Value {
        let (text, level, port) = match self.remote.status() {
            RemoteStatus::Off => ("Off".to_string(), "off", None),
            RemoteStatus::Running { port } => ("Running".to_string(), "ok", Some(port)),
            RemoteStatus::Error(e) => (e, "bad", None),
        };
        let urls: Vec<String> = port
            .map(|p| xair_remote::lan_addresses().into_iter().map(|ip| format!("http://{ip}:{p}/")).collect())
            .unwrap_or_default();
        json!({"text": text, "level": level, "clients": self.remote.clients(), "urls": urls})
    }
}
