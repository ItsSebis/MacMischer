//! The knob against the in-process mock mixer.

use std::time::{Duration, Instant};
use xair_core::{Mixer, Status, Timing};
use xair_knob::config::{Config, Target};
use xair_knob::engine::{Engine, Handled, REFRESH};
use xair_knob::knob::Input;
use xair_mock::MockMixer;
use xair_proto::{fader, Value};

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

fn timing() -> Timing {
    Timing { lost_after: Duration::from_millis(500), hello_every: Duration::from_millis(100), ..Timing::default() }
}

fn engine(mock: &MockMixer, target: &str) -> Engine {
    let cfg = Config { target: Target::parse(target).unwrap(), ..Config::example() };
    let e = Engine::new(&cfg, Mixer::connect_with(mock.addr(), timing()));
    wait_for("connected", || e.mixer().status() == Status::Connected);
    e
}

fn mock_db(mock: &MockMixer, path: &str) -> f32 {
    match mock.get(path) {
        Some(Value::Float(f)) => fader::to_db(f),
        other => panic!("{path}: {other:?}"),
    }
}

#[test]
fn turn_reaches_the_mixer() {
    let mock = MockMixer::start(); // faders start at 0 dB
    let mut e = engine(&mock, "B3");
    let t = Instant::now();
    assert_eq!(e.handle(Input::Turn(-1), t), Handled::Applied);
    wait_for("-1 dB on bus 3", || (mock_db(&mock, "/bus/3/mix/fader") + 1.0).abs() < 0.2);
    assert_eq!(e.handle(Input::Turn(1), t + Duration::from_secs(1)), Handled::Applied);
    assert_eq!(e.handle(Input::Turn(1), t + Duration::from_secs(2)), Handled::Nothing, "cap 0 dB");
    e.handle(Input::Press, t + Duration::from_secs(3));
    wait_for("bus 3 muted", || mock.get("/bus/3/mix/on") == Some(Value::Int(0)));
}

#[test]
fn a_change_made_elsewhere_is_the_next_starting_point() {
    let mock = MockMixer::start();
    let mut e = engine(&mock, "B3");
    // Another client moves the fader; the mock pushes it, and the refresh query would catch it too.
    mock.console_set("/bus/3/mix/fader", Value::Float(fader::from_db(-20.0)));
    let now = Instant::now();
    e.tick(now);
    wait_for("knob sees -20 dB", || e.state().level.is_some_and(|f| (fader::to_db(f) + 20.0).abs() < 0.2));
    e.handle(Input::Turn(1), now);
    wait_for("-19 dB, not 0 + 1", || (mock_db(&mock, "/bus/3/mix/fader") + 19.0).abs() < 0.2);
    assert!(e.tick(now + REFRESH).is_none(), "status unchanged");
}

#[test]
fn send_target_and_refusal_while_offline() {
    let mock = MockMixer::start(); // sends start at -inf
    let mut e = engine(&mock, "5 > B1");
    let t = Instant::now();
    e.handle(Input::Turn(1), t);
    wait_for("send at the floor", || (mock_db(&mock, "/ch/05/mix/01/level") + 40.0).abs() < 0.2);
    mock.set_offline(true);
    wait_for("lost", || e.mixer().status() == Status::Lost);
    assert_eq!(e.handle(Input::Turn(1), t + Duration::from_secs(1)), Handled::Refused);
    assert_eq!(e.tick(t), Some(Status::Lost));
}
