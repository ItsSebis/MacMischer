//! MacMischer headless host: runs the web remote (and its network announcement for the iOS app)
//! without a window, e.g. on a Raspberry Pi as a systemd service, with a password-protected admin
//! page for the remote settings and Updates. Setup and operation: docs/HEADLESS.md.
//!
//! ```text
//! macmischer-headless [--dir <state folder>] [--mock]   serve (the default)
//! macmischer-headless [--dir <state folder>] set-password
//! ```

mod admin;
mod config;
mod host;
mod update;

use config::Paths;
use std::path::PathBuf;
use std::sync::mpsc::Sender;

/// Where settings live when neither `--dir` nor systemd's `STATE_DIRECTORY` say otherwise.
const DEFAULT_DIR: &str = "/var/lib/macmischer";

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = args
        .iter()
        .position(|a| a == "--dir")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("STATE_DIRECTORY").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DIR));
    let paths = Paths { dir };
    if args.iter().any(|a| a == "set-password") {
        set_password(&paths);
    } else if let Some(unknown) = args.iter().find(|a| a.starts_with('-') && *a != "--dir" && *a != "--mock") {
        eprintln!("unknown option {unknown}; usage: macmischer-headless [--dir <folder>] [--mock] [set-password]");
        std::process::exit(2);
    } else {
        serve(paths, args.iter().any(|a| a == "--mock"));
    }
}

fn set_password(paths: &Paths) {
    let ask = |prompt| rpassword::prompt_password(prompt).unwrap_or_else(|e| fail(&format!("cannot read the password: {e}")));
    let first = ask("New admin password: ");
    if ask("Repeat it: ") != first {
        fail("The passwords differ; nothing was changed.");
    }
    if let Err(e) = paths.set_password(&first) {
        fail(&e);
    }
    println!("Admin password saved in {}.", paths.dir.display());
}

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(1);
}

fn serve(paths: Paths, mock: bool) {
    // The mock mixer lives as long as the host (try it all on a laptop: `--mock`).
    let mock = mock.then(xair_mock::MockMixer::start);
    let host = host::Host::new(paths.clone(), mock.as_ref().map(|m| m.addr()));
    if !paths.has_password() {
        tracing::warn!("no admin password set; run `macmischer-headless set-password` to use the admin page");
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let port = host.admin_port();
    std::thread::Builder::new().name("admin".into()).spawn(move || serve_admin(port, tx, paths)).expect("admin thread");
    // Returning drops the host, which withdraws the network announcement; then leave, admin thread and all.
    host.run(rx);
    drop(mock);
    std::process::exit(0);
}

fn serve_admin(port: u16, host: Sender<host::Cmd>, paths: Paths) {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio runtime");
    rt.block_on(async move {
        let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
            Ok(l) => l,
            Err(e) => fail(&format!("cannot serve the admin page on port {port}: {e}")),
        };
        tracing::info!("admin page on port {port}");
        let quit = host.clone();
        let app = admin::router(host, paths);
        let served = axum::serve(listener, app).with_graceful_shutdown(async move {
            stop_signal().await;
            let _ = quit.send(host::Cmd::Quit);
        });
        if let Err(e) = served.await {
            fail(&format!("admin page: {e}"));
        }
    });
}

/// Ctrl-C, or SIGTERM from the service manager.
async fn stop_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
