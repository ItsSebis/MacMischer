//! Runs the knob against a live mixer: reads the target's state, refuses input until the mixer is
//! synced, writes through `Mixer::set` (coalesced, linked pairs mirrored) and keeps the target
//! fresh by querying it, so a change made elsewhere is the starting point of the next turn even
//! if the mixer's change pushes do not arrive.

use crate::config::{Config, Target};
use crate::knob::{Input, Knob, TargetState};
use std::time::{Duration, Instant};
use xair_core::{Mixer, Status};
use xair_proto::{Param, Value};

/// How often the target's level (and mute) are re-queried.
pub const REFRESH: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handled {
    /// Writes were sent.
    Applied,
    /// Nothing to change (at the cap, unknown state, …).
    Nothing,
    /// The mixer is not connected and synced: the input was dropped.
    Refused,
}

pub struct Engine {
    knob: Knob,
    mixer: Mixer,
    last_refresh: Option<Instant>,
    last_status: Option<Status>,
}

impl Engine {
    pub fn new(cfg: &Config, mixer: Mixer) -> Engine {
        Engine { knob: Knob::new(cfg), mixer, last_refresh: None, last_status: None }
    }

    pub fn mixer(&self) -> &Mixer {
        &self.mixer
    }

    pub fn target(&self) -> Target {
        self.knob.target()
    }

    pub fn state(&self) -> TargetState {
        let st = self.mixer.state();
        let level = st.get(self.target().level_param()).and_then(Value::as_f32);
        let on = match self.target() {
            Target::Fader(s) => st.get(Param::On(s)).and_then(Value::as_i32).map(|v| v != 0),
            Target::Send(..) => None,
        };
        TargetState { level, on }
    }

    pub fn handle(&mut self, input: Input, now: Instant) -> Handled {
        if self.mixer.status() != Status::Connected {
            return Handled::Refused;
        }
        let writes = self.knob.apply(input, self.state(), now);
        if writes.is_empty() {
            return Handled::Nothing;
        }
        for (p, v) in writes {
            self.mixer.set(p, v);
        }
        Handled::Applied
    }

    /// Call often (every ~100 ms): refreshes the target and reports status changes.
    /// Returns the status when it changed since the last call.
    pub fn tick(&mut self, now: Instant) -> Option<Status> {
        let status = self.mixer.status();
        if status == Status::Connected && self.last_refresh.is_none_or(|t| now.saturating_duration_since(t) >= REFRESH) {
            for p in self.target().watched() {
                self.mixer.send_raw(&p.path(), vec![]); // a query: the reply updates the state
            }
            self.last_refresh = Some(now);
        }
        let changed = self.last_status != Some(status);
        self.last_status = Some(status);
        changed.then_some(status)
    }
}
