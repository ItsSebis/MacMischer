//! Built-in web remote: a small HTTP + WebSocket server (own thread, tokio) that lets
//! phones/tablets control selected strips. Protocol: docs/REMOTE.md.
//!
//! The app owns a [`Remote`]; it passes the current mixer with [`Remote::set_mixer`] and the
//! configuration with [`Remote::configure`]. Changing the port restarts the listener.
//!
//! With an [`Identity`] set and announcing switched on ([`Remote::set_announce`]), a running
//! remote is also announced on the local network (`_macmischer._tcp`) for the iOS app.

pub mod announce;
pub mod config;
mod session;

pub use announce::PROTOCOL_VERSION;
pub use config::{PageConfig, RemoteConfig, DEFAULT_PORT};

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use xair_core::Mixer;

/// How often the announcement is checked against the current state (mixer name, PIN).
const ANNOUNCE_EVERY: Duration = Duration::from_secs(2);

/// Who this server is, for native clients: a stable ID and a display name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identity {
    /// Stable across networks, IP changes and renames (the app keeps it in its preferences).
    pub id: String,
    /// Shown in client lists, e.g. the computer's name.
    pub name: String,
}

/// A new random server ID (16 hex digits).
pub fn new_server_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    h.write_u32(std::process::id());
    format!("{:016x}", h.finish())
}

/// The computer's name for client lists ("Sebis-MacBook" from "Sebis-MacBook.local").
pub fn default_instance_name() -> String {
    let host = gethostname::gethostname().to_string_lossy().into_owned();
    let name = host.split('.').next().unwrap_or("").trim();
    if name.is_empty() { "MacMischer".into() } else { name.into() }
}

const INDEX_HTML: &str = include_str!("../web/index.html");
const MANIFEST: &str = include_str!("../web/manifest.webmanifest");
const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon/icon-512.png");

/// State shared between the app and all connections.
pub(crate) struct Shared {
    pub mixer: RwLock<Option<Arc<Mixer>>>,
    pub config: RwLock<RemoteConfig>,
    /// Console lock: only mutes are accepted from remotes.
    pub locked: AtomicBool,
    pub clients: AtomicUsize,
    /// Bumped on config change so sessions re-send pages.
    pub config_gen: AtomicUsize,
    pub identity: RwLock<Identity>,
    /// Announce on the local network while running (needs an identity).
    pub announce: AtomicBool,
    /// Port the server is listening on, 0 when not running.
    pub running_port: AtomicU16,
}

impl Shared {
    fn mixer_name(&self) -> String {
        let m = self.mixer.read().unwrap();
        m.as_ref().and_then(|m| m.state().info.as_ref().map(|i| i.name.clone())).unwrap_or_default()
    }

    /// The announcement wanted right now, if any.
    fn advert(&self) -> Option<announce::Advert> {
        let port = self.running_port.load(Ordering::Relaxed);
        let id = self.identity.read().unwrap().clone();
        if port == 0 || !self.announce.load(Ordering::Relaxed) || id.id.is_empty() {
            return None;
        }
        Some(announce::Advert {
            instance: id.name,
            id: id.id,
            port,
            mixer: self.mixer_name(),
            pin: !self.config.read().unwrap().pin.is_empty(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteStatus {
    Off,
    Running { port: u16 },
    Error(String),
}

struct Server {
    port: u16,
    shutdown: tokio::sync::oneshot::Sender<()>,
}

pub struct Remote {
    shared: Arc<Shared>,
    rt: tokio::runtime::Runtime,
    server: Option<Server>,
    status: Arc<Mutex<RemoteStatus>>,
    announcer: Arc<Mutex<announce::Announcer>>,
}

impl Default for Remote {
    fn default() -> Self {
        Self::new()
    }
}

impl Remote {
    pub fn new() -> Remote {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("xair-remote")
            .enable_all()
            .build()
            .expect("tokio runtime");
        let shared = Arc::new(Shared {
            mixer: RwLock::new(None),
            config: RwLock::new(RemoteConfig::default()),
            locked: AtomicBool::new(false),
            clients: AtomicUsize::new(0),
            config_gen: AtomicUsize::new(0),
            identity: RwLock::new(Identity::default()),
            announce: AtomicBool::new(false),
            running_port: AtomicU16::new(0),
        });
        let announcer = Arc::new(Mutex::new(announce::Announcer::default()));
        // Follows changes the app does not report (mixer connects, renamed) and keeps going while
        // the window is hidden in the menu bar.
        let (sh, an) = (shared.clone(), announcer.clone());
        rt.spawn(async move {
            let mut every = tokio::time::interval(ANNOUNCE_EVERY);
            loop {
                every.tick().await;
                let want = sh.advert();
                an.lock().unwrap().update(want);
            }
        });
        Remote { shared, rt, server: None, status: Arc::new(Mutex::new(RemoteStatus::Off)), announcer }
    }

    /// Set who this server is (stable ID and display name) for `hello`, `/api/info` and the
    /// announcement.
    pub fn set_identity(&self, id: Identity) {
        *self.shared.identity.write().unwrap() = id;
        self.refresh_announce();
    }

    /// Announce on the local network while the remote runs (off by default).
    pub fn set_announce(&self, on: bool) {
        self.shared.announce.store(on, Ordering::Relaxed);
        self.refresh_announce();
    }

    fn refresh_announce(&self) {
        let want = self.shared.advert();
        self.announcer.lock().unwrap().update(want);
    }

    pub fn set_mixer(&self, mixer: Option<Arc<Mixer>>) {
        *self.shared.mixer.write().unwrap() = mixer;
    }

    pub fn set_locked(&self, locked: bool) {
        self.shared.locked.store(locked, Ordering::Relaxed);
    }

    pub fn clients(&self) -> usize {
        self.shared.clients.load(Ordering::Relaxed)
    }

    pub fn status(&self) -> RemoteStatus {
        self.status.lock().unwrap().clone()
    }

    /// Apply a configuration: starts/stops/restarts the server as needed. Cheap if unchanged.
    pub fn configure(&mut self, cfg: &RemoteConfig) {
        {
            let mut cur = self.shared.config.write().unwrap();
            if *cur != *cfg {
                *cur = cfg.clone();
                self.shared.config_gen.fetch_add(1, Ordering::Relaxed);
            }
        }
        let want = cfg.enabled.then_some(cfg.port);
        let have = self.server.as_ref().map(|s| s.port);
        if want == have && !matches!(self.status(), RemoteStatus::Error(_)) {
            return;
        }
        if let Some(s) = self.server.take() {
            let _ = s.shutdown.send(());
        }
        *self.status.lock().unwrap() = RemoteStatus::Off;
        self.shared.running_port.store(0, Ordering::Relaxed);
        if let Some(port) = want {
            self.start(port);
        }
        self.refresh_announce();
    }

    fn start(&mut self, port: u16) {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let app = Router::new()
            .route("/", get(index))
            .route("/manifest.webmanifest", get(manifest))
            .route("/icon.png", get(icon))
            .route("/api/info", get(info))
            .route("/ws", get(ws))
            .with_state(self.shared.clone());
        let status = self.status.clone();
        let shared = self.shared.clone();
        // Bind synchronously so errors (port in use) show up immediately.
        let listener = self.rt.block_on(tokio::net::TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port))));
        match listener {
            Ok(l) => {
                *status.lock().unwrap() = RemoteStatus::Running { port };
                self.shared.running_port.store(port, Ordering::Relaxed);
                tracing::info!("web remote on port {port}");
                self.rt.spawn(async move {
                    let r = axum::serve(l, app)
                        .with_graceful_shutdown(async {
                            let _ = rx.await;
                        })
                        .await;
                    if let Err(e) = r {
                        shared.running_port.store(0, Ordering::Relaxed);
                        *status.lock().unwrap() = RemoteStatus::Error(e.to_string());
                    }
                });
                self.server = Some(Server { port, shutdown: tx });
            }
            Err(e) => {
                tracing::warn!("web remote: cannot listen on {port}: {e}");
                *status.lock().unwrap() = RemoteStatus::Error(format!("port {port}: {e}"));
            }
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        if let Some(s) = self.server.take() {
            let _ = s.shutdown.send(());
        }
        self.announcer.lock().unwrap().shutdown();
    }
}

/// Addresses phones can use (IPv4, non-loopback). Container/VM bridges are hidden;
/// VPN interfaces (Tailscale etc.) come after the LAN ones.
pub fn lan_addresses() -> Vec<IpAddr> {
    const HIDDEN: [&str; 5] = ["docker", "br-", "veth", "virbr", "vmnet"];
    const VPN: [&str; 3] = ["tailscale", "utun", "wg"];
    let mut v: Vec<(bool, IpAddr)> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback() && i.ip().is_ipv4())
        .filter(|i| !HIDDEN.iter().any(|p| i.name.starts_with(p)))
        .map(|i| (VPN.iter().any(|p| i.name.starts_with(p)), i.ip()))
        .collect();
    v.sort_by_key(|(vpn, ip)| (*vpn, *ip));
    v.into_iter().map(|(_, ip)| ip).collect()
}

async fn index() -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], INDEX_HTML).into_response()
}

/// Identifies the server to native clients (e.g. the iOS app's network scan). Reveals nothing the
/// network announcement does not already carry.
async fn info(State(shared): State<Arc<Shared>>) -> Response {
    let id = shared.identity.read().unwrap().clone();
    let body = serde_json::json!({
        "app": "macmischer",
        "v": PROTOCOL_VERSION,
        "id": id.id,
        "name": id.name,
        "mixer": shared.mixer_name(),
        "pin": !shared.config.read().unwrap().pin.is_empty(),
    });
    ([(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")], body.to_string()).into_response()
}

async fn manifest() -> Response {
    ([(header::CONTENT_TYPE, "application/manifest+json")], MANIFEST).into_response()
}

async fn icon() -> Response {
    ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "max-age=86400")], ICON_PNG).into_response()
}

/// Origin must match Host (blocks other web pages from driving the mixer via the user's browser).
pub fn origin_ok(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true; // non-browser clients
    };
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    let origin_host = origin.split("://").nth(1).unwrap_or("");
    !host.is_empty() && origin_host.eq_ignore_ascii_case(host)
}

async fn ws(State(shared): State<Arc<Shared>>, headers: HeaderMap, up: WebSocketUpgrade) -> Response {
    if !origin_ok(&headers) {
        return (StatusCode::FORBIDDEN, "origin not allowed").into_response();
    }
    up.max_message_size(4096).on_upgrade(move |sock| session::run(shared, sock))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn origin_check() {
        let mut h = HeaderMap::new();
        assert!(origin_ok(&h));
        h.insert(header::HOST, HeaderValue::from_static("10.5.5.199:8018"));
        h.insert(header::ORIGIN, HeaderValue::from_static("http://10.5.5.199:8018"));
        assert!(origin_ok(&h));
        h.insert(header::ORIGIN, HeaderValue::from_static("https://evil.example"));
        assert!(!origin_ok(&h));
    }
}
