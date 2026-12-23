//! Knob logic, free of hardware and network: inputs plus the target's current state in, the
//! mixer writes out.

use crate::config::{Config, Target};
use std::time::{Duration, Instant};
use xair_proto::{fader, Param, Value};

/// Held at least this long, a press counts as a long press (go to the home level).
pub const LONG_PRESS: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    /// Whole detents, positive = clockwise (up).
    Turn(i32),
    Press,
    LongPress,
}

/// What the knob needs to know about its target right now (`None` = not synced yet).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TargetState {
    /// Level as fader position 0..1 (fader or send).
    pub level: Option<f32>,
    /// Strip unmuted (unused for a send target).
    pub on: Option<bool>,
}

#[derive(Debug)]
pub struct Knob {
    target: Target,
    step_db: f32,
    floor_db: f32,
    max_db: f32,
    home_db: f32,
    last_turn: Option<Instant>,
    /// Send level before a press muted the send (sends have no mute of their own).
    send_before_mute: Option<f32>,
}

/// Step multiplier for a turn arriving `dt` after the previous one: spin fast to travel far.
pub fn accel(dt: Option<Duration>) -> f32 {
    match dt {
        Some(d) if d < Duration::from_millis(25) => 4.0,
        Some(d) if d < Duration::from_millis(60) => 2.0,
        _ => 1.0,
    }
}

impl Knob {
    pub fn new(cfg: &Config) -> Knob {
        Knob {
            target: cfg.target,
            step_db: cfg.step_db,
            floor_db: cfg.floor_db,
            max_db: cfg.max_db,
            home_db: cfg.home_db.min(cfg.max_db),
            last_turn: None,
            send_before_mute: None,
        }
    }

    pub fn target(&self) -> Target {
        self.target
    }

    /// The writes for one input; empty when there is nothing to do (or the state is not known).
    pub fn apply(&mut self, input: Input, st: TargetState, now: Instant) -> Vec<(Param, Value)> {
        let level = self.target.level_param();
        match input {
            Input::Turn(0) => vec![],
            Input::Turn(n) => {
                let dt = self.last_turn.map(|t| now.saturating_duration_since(t));
                self.last_turn = Some(now);
                let Some(cur) = st.level else { return vec![] };
                self.send_before_mute = None; // turning takes over from a muted send
                let new = self.step(cur, n as f32 * self.step_db * accel(dt));
                if new == cur { vec![] } else { vec![(level, Value::Float(new))] }
            }
            Input::Press => match self.target {
                Target::Send(..) => {
                    let Some(cur) = st.level else { return vec![] };
                    match self.send_before_mute.take() {
                        Some(before) if cur == 0.0 => vec![(level, Value::Float(before))],
                        _ if cur > 0.0 => {
                            self.send_before_mute = Some(cur);
                            vec![(level, Value::Float(0.0))]
                        }
                        _ => vec![],
                    }
                }
                Target::Fader(s) => match st.on {
                    Some(on) => vec![(Param::On(s), Value::Int(i32::from(!on)))],
                    None => vec![],
                },
            },
            Input::LongPress => {
                self.send_before_mute = None;
                vec![(level, Value::Float(fader::quantize(fader::from_db(self.home_db))))]
            }
        }
    }

    /// New fader position after moving `db` from `cur`, in dB, with the floor and the cap.
    fn step(&self, cur: f32, db: f32) -> f32 {
        let cur_db = fader::to_db(cur);
        if db > 0.0 && cur_db >= self.max_db {
            return cur; // at or above the cap (set elsewhere): never jump down on an up-turn
        }
        let new_db = if cur_db == f32::NEG_INFINITY || cur_db < self.floor_db {
            if db > 0.0 { self.floor_db } else { return 0.0 }
        } else {
            let t = cur_db + db;
            if t < self.floor_db {
                return 0.0; // below the floor is off
            }
            // The cap limits turning up; from above it (set elsewhere), down moves one step.
            if db > 0.0 { t.min(self.max_db) } else { t }
        };
        fader::quantize(fader::from_db(new_db))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xair_proto::{SendTo, StripId};

    fn cfg(target: Target) -> Config {
        Config { target, ..Config::example() }
    }

    fn fader_knob() -> Knob {
        Knob::new(&cfg(Target::Fader(StripId::Bus(3))))
    }

    fn at(db: f32) -> TargetState {
        TargetState { level: Some(fader::quantize(fader::from_db(db))), on: Some(true) }
    }

    fn db_of(w: &[(Param, Value)]) -> f32 {
        match w {
            [(_, Value::Float(f))] => fader::to_db(*f),
            other => panic!("expected one level write, got {other:?}"),
        }
    }

    /// Far enough apart that acceleration stays ×1.
    fn slow(i: u32) -> Instant {
        Instant::now() + Duration::from_secs(u64::from(i))
    }

    #[test]
    fn one_detent_is_one_db_on_every_segment() {
        for start in [-35.0, -20.0, -5.0, -1.0] {
            let mut k = fader_knob();
            let up = db_of(&k.apply(Input::Turn(1), at(start), slow(0)));
            assert!((up - (start + 1.0)).abs() < 0.2, "{start} → {up}");
            let down = db_of(&k.apply(Input::Turn(-1), at(start), slow(1)));
            assert!((down - (start - 1.0)).abs() < 0.2, "{start} → {down}");
        }
    }

    #[test]
    fn cap_holds_and_never_jumps_down_from_above() {
        let mut k = fader_knob(); // max 0 dB
        assert!((db_of(&k.apply(Input::Turn(1), at(-0.5), slow(0))) - 0.0).abs() < 0.1);
        assert!(k.apply(Input::Turn(1), at(0.0), slow(1)).is_empty());
        assert!(k.apply(Input::Turn(1), at(6.0), slow(2)).is_empty(), "above the cap: up does nothing");
        let down = db_of(&k.apply(Input::Turn(-1), at(6.0), slow(3)));
        assert!((down - 5.0).abs() < 0.2, "down still works from above the cap");
    }

    #[test]
    fn floor_and_off() {
        let mut k = fader_knob(); // floor -40 dB
        assert_eq!(k.apply(Input::Turn(-1), at(-40.0), slow(0)), [(Param::Fader(StripId::Bus(3)), Value::Float(0.0))]);
        let off = TargetState { level: Some(0.0), on: Some(true) };
        assert!(k.apply(Input::Turn(-1), off, slow(1)).is_empty());
        assert!((db_of(&k.apply(Input::Turn(1), off, slow(2))) + 40.0).abs() < 0.2);
    }

    #[test]
    fn fast_spins_accelerate() {
        let mut k = fader_knob();
        let t = Instant::now();
        k.apply(Input::Turn(1), at(-30.0), t);
        let fast = db_of(&k.apply(Input::Turn(1), at(-30.0), t + Duration::from_millis(10)));
        assert!((fast - -26.0).abs() < 0.2, "×4 below 25 ms: {fast}");
        let medium = db_of(&k.apply(Input::Turn(1), at(-30.0), t + Duration::from_millis(50)));
        assert!((medium - -28.0).abs() < 0.2, "×2 below 60 ms: {medium}");
    }

    #[test]
    fn unknown_state_writes_nothing() {
        let mut k = fader_knob();
        assert!(k.apply(Input::Turn(1), TargetState::default(), slow(0)).is_empty());
        assert!(k.apply(Input::Press, TargetState::default(), slow(1)).is_empty());
    }

    #[test]
    fn press_mutes_a_fader_target_and_long_press_goes_home() {
        let mut k = fader_knob();
        let b3 = StripId::Bus(3);
        assert_eq!(k.apply(Input::Press, at(-10.0), slow(0)), [(Param::On(b3), Value::Int(0))]);
        let muted = TargetState { on: Some(false), ..at(-10.0) };
        assert_eq!(k.apply(Input::Press, muted, slow(1)), [(Param::On(b3), Value::Int(1))]);
        assert!((db_of(&k.apply(Input::LongPress, at(-30.0), slow(2))) + 15.0).abs() < 0.2);
    }

    #[test]
    fn home_is_capped() {
        let mut k = Knob::new(&Config { max_db: -20.0, ..cfg(Target::Fader(StripId::Main)) });
        assert!((db_of(&k.apply(Input::LongPress, at(-30.0), slow(0))) + 20.0).abs() < 0.2);
    }

    #[test]
    fn press_on_a_send_target_mutes_and_restores_the_level() {
        let t = Target::Send(StripId::Ch(5), SendTo::Bus(1));
        let mut k = Knob::new(&cfg(t));
        let p = Param::SendLevel(StripId::Ch(5), SendTo::Bus(1));
        let before = at(-12.0).level.unwrap();
        assert_eq!(k.apply(Input::Press, at(-12.0), slow(0)), [(p, Value::Float(0.0))]);
        let off = TargetState { level: Some(0.0), on: None };
        assert_eq!(k.apply(Input::Press, off, slow(1)), [(p, Value::Float(before))]);
        // Muted by press, then turned: the turn wins and the next press mutes again.
        k.apply(Input::Press, at(-12.0), slow(2));
        k.apply(Input::Turn(1), off, slow(3));
        assert_eq!(k.apply(Input::Press, at(-40.0), slow(4)), [(p, Value::Float(0.0))]);
    }
}
