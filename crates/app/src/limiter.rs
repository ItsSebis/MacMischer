//! Safety limiter: the main LR compressor set up as a near-limiter (peak detection, 100:1,
//! fastest attack). The Console saves the operator's own compressor settings when arming and puts
//! them back when disarming.
//!
//! Not a brickwall: the mixer's compressor has no lookahead, so the first transient can pass, and
//! an input clipping at its converter is upstream of it.

use xair_proto::proc::RATIOS;
use xair_proto::{Param, Proc, StripId, Value};

pub const DEFAULT_THR_DB: f32 = -3.0;
/// Range offered for the threshold preference.
pub const THR_RANGE: std::ops::RangeInclusive<f32> = -12.0..=0.0;

/// Real-world target of each main-compressor parameter the limiter owns (ints as enum index).
/// The threshold is not here: it comes from the preference, and the operator may trim it while
/// armed without the limiter counting as changed.
const SHAPE: [(Proc, f32); 12] = [
    (Proc::DynOn, 1.0),
    (Proc::DynMode, 0.0), // COMP
    (Proc::DynDet, 0.0),  // PEAK
    (Proc::DynRatio, (RATIOS.len() - 1) as f32), // 100:1
    (Proc::DynKnee, 0.0),
    (Proc::DynAttack, 0.0),
    (Proc::DynHold, 1.0),
    (Proc::DynRelease, 150.0),
    (Proc::DynMgain, 0.0),
    (Proc::DynMix, 100.0),
    (Proc::DynAuto, 0.0),
    (Proc::DynFilterOn, 0.0),
];

/// Every parameter the limiter writes (saved before arming, restored on disarm).
pub fn params() -> Vec<Proc> {
    SHAPE.iter().map(|(p, _)| *p).chain([Proc::DynThr]).collect()
}

/// Whether an edit to `p` touches the limiter's shape (a threshold trim does not).
pub fn owns_shape(p: Param) -> bool {
    matches!(p, Param::Proc(StripId::Main, pr) if SHAPE.iter().any(|(q, _)| *q == pr))
}

fn wire(p: Proc, v: f32) -> Value {
    if p.is_int() {
        Value::Int(v as i32)
    } else {
        Value::Float(p.scale().map_or(v, |s| s.from_value(v)))
    }
}

/// The writes that arm the limiter with threshold `thr_db` (clamped to [`THR_RANGE`]).
pub fn plan(thr_db: f32) -> Vec<(Param, Value)> {
    let thr = thr_db.clamp(*THR_RANGE.start(), *THR_RANGE.end());
    SHAPE
        .iter()
        .chain(std::iter::once(&(Proc::DynThr, thr)))
        .map(|&(p, v)| (Param::Proc(StripId::Main, p), wire(p, v)))
        .collect()
}

/// Whether the main compressor currently has the limiter's shape (any threshold). Floats match
/// within 1 % of their range, so the mixer's own rounding does not count as a change.
pub fn is_armed(get: impl Fn(Param) -> Option<Value>) -> bool {
    SHAPE.iter().all(|&(p, v)| {
        let Some(cur) = get(Param::Proc(StripId::Main, p)) else { return false };
        match (wire(p, v), cur) {
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => (a - b).abs() <= 0.01,
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn applied(thr: f32) -> HashMap<Param, Value> {
        plan(thr).into_iter().collect()
    }

    #[test]
    fn plan_writes_wire_values() {
        let m = applied(-3.0);
        let main = |p| m[&Param::Proc(StripId::Main, p)].clone();
        assert_eq!(main(Proc::DynRatio), Value::Int(11));
        assert_eq!(main(Proc::DynOn), Value::Int(1));
        assert_eq!(main(Proc::DynThr), Value::Float(0.95)); // -60..0 dB
        assert_eq!(main(Proc::DynAttack), Value::Float(0.0));
        assert_eq!(main(Proc::DynMix), Value::Float(1.0));
        assert_eq!(m.len(), params().len());
        assert!(m.keys().all(|p| matches!(p, Param::Proc(StripId::Main, _))));
    }

    #[test]
    fn threshold_is_clamped() {
        assert_eq!(applied(-40.0)[&Param::Proc(StripId::Main, Proc::DynThr)], Value::Float(0.8));
        assert_eq!(applied(6.0)[&Param::Proc(StripId::Main, Proc::DynThr)], Value::Float(1.0));
    }

    #[test]
    fn armed_after_plan_with_any_threshold_and_small_rounding() {
        let mut m = applied(-3.0);
        assert!(is_armed(|p| m.get(&p).cloned()));
        m.insert(Param::Proc(StripId::Main, Proc::DynThr), Value::Float(0.5));
        assert!(is_armed(|p| m.get(&p).cloned()), "threshold trims keep it armed");
        m.insert(Param::Proc(StripId::Main, Proc::DynRelease), Value::Float(0.515));
        assert!(is_armed(|p| m.get(&p).cloned()), "mixer rounding is tolerated");
    }

    #[test]
    fn not_armed_when_the_shape_differs_or_is_unknown() {
        let mut m = applied(-3.0);
        m.insert(Param::Proc(StripId::Main, Proc::DynRatio), Value::Int(3));
        assert!(!is_armed(|p| m.get(&p).cloned()));
        assert!(!is_armed(|_| None), "not synced yet");
    }

    #[test]
    fn owns_shape_but_not_threshold_or_other_strips() {
        assert!(owns_shape(Param::Proc(StripId::Main, Proc::DynRatio)));
        assert!(!owns_shape(Param::Proc(StripId::Main, Proc::DynThr)));
        assert!(!owns_shape(Param::Proc(StripId::Bus(1), Proc::DynRatio)));
        assert!(!owns_shape(Param::Fader(StripId::Main)));
    }
}
