//! The admin page: one HTML page and a small JSON API behind the admin password.
//! Sessions are random tokens in an HttpOnly, SameSite=Strict cookie, kept in memory (a restart
//! signs everyone out). Wrong passwords are answered after a pause, one attempt at a time.

use crate::config::{Paths, Settings};
use crate::host::{Cmd, Reply};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PAGE: &str = include_str!("../web/admin.html");
const COOKIE: &str = "mm_admin";
const SESSION_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
const WRONG_PASSWORD_PAUSE: Duration = Duration::from_secs(1);

pub struct Admin {
    host: Sender<Cmd>,
    paths: Paths,
    sessions: Mutex<HashMap<String, Instant>>,
    /// One password check at a time, so the pause after a wrong one limits guessing.
    login: tokio::sync::Mutex<()>,
}

pub fn router(host: Sender<Cmd>, paths: Paths) -> Router {
    let admin = Arc::new(Admin { host, paths, sessions: Mutex::default(), login: Default::default() });
    let api = Router::new()
        .route("/api/status", get(status))
        .route("/api/settings", put(save))
        .route("/api/mixers", get(mixers))
        .route("/api/update/check", post(check_update))
        .route("/api/update/install", post(install_update))
        .route("/api/password", post(change_password))
        .route("/api/import", post(import_pages))
        .route("/api/logout", post(logout))
        .layer(middleware::from_fn_with_state(admin.clone(), require_session));
    Router::new()
        .route("/", get(page))
        .route("/api/login", post(login))
        .merge(api)
        .layer(middleware::from_fn(same_origin))
        .with_state(admin)
}

impl Admin {
    /// Ask the host something; None when it is gone (shutting down).
    async fn ask<T>(&self, cmd: impl FnOnce(Reply<T>) -> Cmd) -> Option<T> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.host.send(cmd(tx)).ok()?;
        rx.await.ok()
    }

    fn new_session(&self) -> String {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).expect("system random number generator");
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, born| born.elapsed() < SESSION_TTL);
        sessions.insert(token.clone(), Instant::now());
        token
    }

    fn valid(&self, token: &str) -> bool {
        self.sessions.lock().unwrap().get(token).is_some_and(|born| born.elapsed() < SESSION_TTL)
    }
}

fn fail(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

fn session_cookie(token: &str, max_age: u64) -> String {
    format!("{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}")
}

/// Changes must come from this page (another site cannot post here through the browser).
async fn same_origin(req: Request, next: Next) -> Response {
    if req.method() != Method::GET && !xair_remote::origin_ok(req.headers()) {
        return fail(StatusCode::FORBIDDEN, "origin not allowed");
    }
    next.run(req).await
}

async fn require_session(State(admin): State<Arc<Admin>>, req: Request, next: Next) -> Response {
    match session_token(req.headers()) {
        Some(t) if admin.valid(t) => next.run(req).await,
        _ => fail(StatusCode::UNAUTHORIZED, "Please sign in"),
    }
}

async fn page() -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], PAGE).into_response()
}

#[derive(Deserialize)]
struct Login {
    password: String,
}

async fn login(State(admin): State<Arc<Admin>>, Json(body): Json<Login>) -> Response {
    if !admin.paths.has_password() {
        return fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "No admin password is set. On the Pi, run: sudo macmischer-headless set-password",
        );
    }
    let _one_at_a_time = admin.login.lock().await;
    let paths = admin.paths.clone();
    let ok = tokio::task::spawn_blocking(move || paths.check_password(&body.password)).await.unwrap_or(false);
    if !ok {
        tokio::time::sleep(WRONG_PASSWORD_PAUSE).await;
        return fail(StatusCode::UNAUTHORIZED, "Wrong password");
    }
    let token = admin.new_session();
    ([(header::SET_COOKIE, session_cookie(&token, SESSION_TTL.as_secs()))], Json(json!({}))).into_response()
}

async fn logout(State(admin): State<Arc<Admin>>, headers: HeaderMap) -> Response {
    if let Some(t) = session_token(&headers) {
        admin.sessions.lock().unwrap().remove(t);
    }
    ([(header::SET_COOKIE, session_cookie("", 0))], Json(json!({}))).into_response()
}

async fn status(State(admin): State<Arc<Admin>>) -> Response {
    match admin.ask(Cmd::Status).await {
        Some(v) => Json(v).into_response(),
        None => gone(),
    }
}

async fn save(State(admin): State<Arc<Admin>>, Json(settings): Json<Settings>) -> Response {
    done(admin.ask(|tx| Cmd::Save(Box::new(settings), tx)).await)
}

fn done(r: Option<Result<(), String>>) -> Response {
    match r {
        Some(Ok(())) => Json(json!({})).into_response(),
        Some(Err(e)) => fail(StatusCode::BAD_REQUEST, &e),
        None => gone(),
    }
}

fn gone() -> Response {
    fail(StatusCode::SERVICE_UNAVAILABLE, "The host is shutting down")
}

/// Mixers answering on the network right now (takes about 1.5 s).
async fn mixers() -> Response {
    let found = tokio::task::spawn_blocking(|| xair_core::discover(&[], Duration::from_millis(1500))).await.unwrap_or_default();
    let list: Vec<_> = found
        .into_iter()
        .map(|(addr, info)| json!({"address": addr.ip().to_string(), "name": info.name, "model": info.model}))
        .collect();
    Json(list).into_response()
}

async fn check_update(State(admin): State<Arc<Admin>>) -> Response {
    done(admin.host.send(Cmd::CheckUpdate).ok().map(Ok))
}

async fn install_update(State(admin): State<Arc<Admin>>) -> Response {
    done(admin.ask(Cmd::InstallUpdate).await)
}

#[derive(Deserialize)]
struct PasswordChange {
    current: String,
    new: String,
}

/// Needs the current password; signs every session out, including this one.
async fn change_password(State(admin): State<Arc<Admin>>, Json(body): Json<PasswordChange>) -> Response {
    let _one_at_a_time = admin.login.lock().await;
    let paths = admin.paths.clone();
    let changed = tokio::task::spawn_blocking(move || {
        if !paths.check_password(&body.current) {
            return Err("The current password is wrong".to_string());
        }
        paths.set_password(&body.new)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    match changed {
        Ok(()) => {
            admin.sessions.lock().unwrap().clear();
            ([(header::SET_COOKIE, session_cookie("", 0))], Json(json!({}))).into_response()
        }
        Err(e) => {
            tokio::time::sleep(WRONG_PASSWORD_PAUSE).await;
            fail(StatusCode::BAD_REQUEST, &e)
        }
    }
}

/// The remote pages of a show file exported from the desktop app; the page adds them to its form.
async fn import_pages(body: String) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct ShowFile {
        remote: xair_remote::RemoteConfig,
    }
    match toml::from_str::<ShowFile>(&body) {
        Ok(show) => Json(show.remote.pages).into_response(),
        Err(_) => fail(StatusCode::BAD_REQUEST, "This is not a MacMischer show file"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn finds_the_session_among_other_cookies() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("a=1; mm_admin=abc; mm_adminx=no"));
        assert_eq!(session_token(&h), Some("abc"));
        h.insert(header::COOKIE, HeaderValue::from_static("mm_adminx=no"));
        assert_eq!(session_token(&h), None);
    }
}
