//! Ducking setup (docs/PROTECTION.md, P2): one input channel's gate in DUCK mode, keyed by another
//! channel, so e.g. the music dips while someone speaks. The mixer does the ducking in real time;
//! this only writes the gate settings. A gate exists only on input channels.
//!
//! Ducking a channel at its gate lowers it everywhere it goes: in every bus it feeds, not only LR.

use xair_proto::meters::keysrc_for_channel;
use xair_proto::{Param, Proc, StripId, Value};

/// GATE_MODES index of DUCK.
pub const MODE_DUCK: i32 = 4;
/// Starting point; the operator trims threshold and depth in the gate section afterwards.
pub const THR_DB: f32 = -40.0;
pub const RANGE_DB: f32 = 10.0;
const ATTACK_MS: f32 = 10.0;
const HOLD_MS: f32 = 300.0;
const RELEASE_MS: f32 = 800.0;

/// Why ducking cannot be set up for this pair.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// The strip to duck has no gate (only input channels do).
    NotAChannel,
    /// The trigger must be another input channel.
    BadTrigger,
}

/// The gate writes that duck `target` under `trigger`.
pub fn plan(target: StripId, trigger: StripId) -> Result<Vec<(Param, Value)>, Refusal> {
    let StripId::Ch(_) = target else { return Err(Refusal::NotAChannel) };
    let StripId::Ch(key) = trigger else { return Err(Refusal::BadTrigger) };
    if trigger == target {
        return Err(Refusal::BadTrigger);
    }
    let real = [
        (Proc::GateOn, 1.0),
        (Proc::GateMode, MODE_DUCK as f32),
        (Proc::GateThr, THR_DB),
        (Proc::GateRange, RANGE_DB),
        (Proc::GateAttack, ATTACK_MS),
        (Proc::GateHold, HOLD_MS),
        (Proc::GateRelease, RELEASE_MS),
    ];
    let mut out: Vec<_> = real.iter().map(|&(p, v)| (Param::Proc(target, p), p.wire(v))).collect();
    out.push((Param::Proc(target, Proc::GateKeySrc), Value::Int(keysrc_for_channel(key))));
    Ok(out)
}

/// The channel `target` currently ducks under, if its gate is on in DUCK mode with a channel key.
pub fn ducked_under(target: StripId, get: impl Fn(Param) -> Option<Value>) -> Option<StripId> {
    let int = |p: Proc| match get(Param::Proc(target, p)) {
        Some(Value::Int(i)) => Some(i),
        _ => None,
    };
    if int(Proc::GateOn)? != 1 || int(Proc::GateMode)? != MODE_DUCK {
        return None;
    }
    let key = int(Proc::GateKeySrc)?;
    (1..=16u8).find(|&n| keysrc_for_channel(n) == key).map(StripId::Ch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn plan_sets_the_gate_to_duck_under_the_trigger() {
        let music = StripId::Ch(9);
        let w: HashMap<Param, Value> = plan(music, StripId::Ch(1)).unwrap().into_iter().collect();
        let real = |p: Proc| match w[&Param::Proc(music, p)] {
            Value::Float(x) => p.scale().unwrap().to_value(x),
            _ => panic!("{p:?} is not a float"),
        };
        assert_eq!(w[&Param::Proc(music, Proc::GateOn)], Value::Int(1));
        assert_eq!(w[&Param::Proc(music, Proc::GateMode)], Value::Int(MODE_DUCK));
        assert_eq!(w[&Param::Proc(music, Proc::GateKeySrc)], Value::Int(keysrc_for_channel(1)));
        assert!((real(Proc::GateThr) - THR_DB).abs() < 0.5);
        assert!((real(Proc::GateRange) - RANGE_DB).abs() < 0.5);
        assert!((real(Proc::GateAttack) - ATTACK_MS).abs() < 1.0);
        assert!((real(Proc::GateHold) - HOLD_MS).abs() < 15.0);
        assert!((real(Proc::GateRelease) - RELEASE_MS).abs() < 40.0);
        assert!(w.keys().all(|p| matches!(p, Param::Proc(s, _) if *s == music)), "only the ducked channel changes");
    }

    #[test]
    fn only_input_channels_and_another_trigger() {
        assert_eq!(plan(StripId::Bus(1), StripId::Ch(1)), Err(Refusal::NotAChannel));
        assert_eq!(plan(StripId::Main, StripId::Ch(1)), Err(Refusal::NotAChannel));
        assert_eq!(plan(StripId::Ch(2), StripId::Ch(2)), Err(Refusal::BadTrigger));
        assert_eq!(plan(StripId::Ch(2), StripId::FxRtn(1)), Err(Refusal::BadTrigger));
    }

    #[test]
    fn reads_back_who_a_channel_ducks_under() {
        let music = StripId::Ch(9);
        let mut st: HashMap<Param, Value> = plan(music, StripId::Ch(3)).unwrap().into_iter().collect();
        let get = |st: &HashMap<Param, Value>| {
            let st = st.clone();
            move |p| st.get(&p).cloned()
        };
        assert_eq!(ducked_under(music, get(&st)), Some(StripId::Ch(3)));
        st.insert(Param::Proc(music, Proc::GateMode), Value::Int(3)); // GATE
        assert_eq!(ducked_under(music, get(&st)), None);
    }
}
