//! `xair-knob [--config <path>] [--mock] [--example]`
//!
//! K1: input comes from the terminal (see `sim`); the GPIO encoder arrives in K2.

use std::net::SocketAddr;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use xair_core::Mixer;
use xair_knob::config::{Config, EXAMPLE};
use xair_knob::engine::{Engine, Handled};

const DEFAULT_CONFIG: &str = "/etc/xair-knob.toml";

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--example") {
        print!("{EXAMPLE}");
        return;
    }
    let mock = args.iter().any(|a| a == "--mock");
    let path = args.iter().position(|a| a == "--config").and_then(|i| args.get(i + 1)).cloned();
    let cfg = match (path.as_deref(), mock) {
        (None, true) => Config::example(),
        (p, _) => {
            let p = p.unwrap_or(DEFAULT_CONFIG);
            let text = std::fs::read_to_string(p).unwrap_or_else(|e| fail(&format!("cannot read {p}: {e}")));
            Config::parse(&text).unwrap_or_else(|e| fail(&format!("{p}: {e}")))
        }
    };

    let _mock = mock.then(xair_mock::MockMixer::start);
    let addr = match &_mock {
        Some(m) => m.addr(),
        None => cfg.addr().unwrap_or_else(|| find(cfg.mixer.as_deref().unwrap_or_default())),
    };
    tracing::info!("controlling {} on the mixer at {addr}", cfg.target);
    let mut engine = Engine::new(&cfg, Mixer::connect(addr));

    let (tx, rx) = mpsc::channel();
    xair_knob::sim::spawn(tx);
    eprintln!("Type + / - (or k / j) and Enter to turn, p to press, h for a long press; Ctrl+D quits.");
    loop {
        let now = Instant::now();
        if let Some(s) = engine.tick(now) {
            tracing::info!("mixer: {s:?}");
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(input) => {
                let r = engine.handle(input, Instant::now());
                let st = engine.state();
                let level = st.level.map_or("?".into(), |f| format!("{:.1} dB", xair_proto::fader::to_db(f)));
                let muted = if st.on == Some(false) { ", muted" } else { "" };
                match r {
                    Handled::Refused => tracing::warn!("mixer not ready; {input:?} ignored"),
                    _ => tracing::info!("{input:?} → {level}{muted}"),
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Broadcast until a mixer with this name answers.
fn find(name: &str) -> SocketAddr {
    tracing::info!("looking for mixer \"{name}\"");
    loop {
        let found = xair_core::discover(&[], Duration::from_millis(800));
        if let Some((a, _)) = found.into_iter().find(|(_, i)| i.name == name) {
            return a;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("xair-knob: {msg}");
    std::process::exit(2);
}
