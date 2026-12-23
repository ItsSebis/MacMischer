//! Undo/redo of parameter edits made in the app (not changes made on the console or other clients).

use std::time::{Duration, Instant};
use xair_proto::{Param, Value};

const MAX: usize = 200;
/// Edits to the same parameter closer together than this form one undo step (a drag).
const COALESCE: Duration = Duration::from_millis(700);

#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    last: Option<(Param, Instant)>,
}

fn tracked(p: Param) -> bool {
    !matches!(p, Param::Solo(_) | Param::SnapIndex | Param::SnapName(_) | Param::MuteGroupOn(_))
}

/// One undo step: the values to write back (usually one parameter; a setup like ducking writes several).
type Step = Vec<(Param, Value)>;

impl History {
    /// Remember that `p` is about to change away from `old`.
    pub fn record(&mut self, p: Param, old: Option<Value>, now: Instant) {
        let Some(old) = old else { return };
        if !tracked(p) {
            return;
        }
        let same = matches!(self.last, Some((lp, t)) if lp == p && now.duration_since(t) < COALESCE);
        self.last = Some((p, now));
        if same {
            return;
        }
        self.push(vec![(p, old)]);
    }

    /// Remember several parameters about to change together, as one undo step (never coalesced).
    pub fn record_group(&mut self, olds: impl IntoIterator<Item = (Param, Option<Value>)>) {
        let step: Step = olds.into_iter().filter(|(p, _)| tracked(*p)).filter_map(|(p, v)| Some((p, v?))).collect();
        if step.is_empty() {
            return;
        }
        self.last = None;
        self.push(step);
    }

    fn push(&mut self, step: Step) {
        self.redo.clear();
        self.undo.push(step);
        if self.undo.len() > MAX {
            self.undo.remove(0);
        }
    }

    /// Pop the last step; `current` gives the live values (they become the redo step). Returns what to write.
    pub fn undo(&mut self, current: impl Fn(Param) -> Option<Value>) -> Option<Step> {
        let step = self.undo.pop()?;
        let back: Step = step.iter().filter_map(|(p, _)| Some((*p, current(*p)?))).collect();
        if !back.is_empty() {
            self.redo.push(back);
        }
        self.last = None;
        Some(step)
    }

    pub fn redo(&mut self, current: impl Fn(Param) -> Option<Value>) -> Option<Step> {
        let step = self.redo.pop()?;
        let back: Step = step.iter().filter_map(|(p, _)| Some((*p, current(*p)?))).collect();
        if !back.is_empty() {
            self.undo.push(back);
        }
        self.last = None;
        Some(step)
    }

    pub fn clear(&mut self) {
        *self = History::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xair_proto::StripId;

    #[test]
    fn coalesces_drag_and_undoes_redoes() {
        let p = Param::Fader(StripId::Ch(1));
        let mut h = History::default();
        let t = Instant::now();
        h.record(p, Some(Value::Float(0.1)), t);
        h.record(p, Some(Value::Float(0.2)), t + Duration::from_millis(100));
        h.record(p, Some(Value::Float(0.3)), t + Duration::from_millis(200));
        assert_eq!(h.undo.len(), 1);
        let live = |_| Some(Value::Float(0.4));
        assert_eq!(h.undo(live), Some(vec![(p, Value::Float(0.1))]));
        assert_eq!(h.undo(live), None);
        assert_eq!(h.redo(|_| Some(Value::Float(0.1))), Some(vec![(p, Value::Float(0.4))]));
    }

    #[test]
    fn new_edit_clears_redo_and_untracked_ignored() {
        let p = Param::On(StripId::Ch(1));
        let mut h = History::default();
        let t = Instant::now();
        h.record(p, Some(Value::Int(1)), t);
        h.undo(|_| Some(Value::Int(0)));
        h.record(p, Some(Value::Int(1)), t + Duration::from_secs(5));
        assert!(h.redo.is_empty());
        h.record(Param::Solo(1), Some(Value::Int(0)), t + Duration::from_secs(9));
        assert_eq!(h.undo.len(), 1);
    }

    #[test]
    fn a_group_is_one_step_both_ways() {
        let (a, b) = (Param::On(StripId::Ch(1)), Param::Fader(StripId::Ch(1)));
        let mut h = History::default();
        let t = Instant::now();
        h.record(a, Some(Value::Int(1)), t);
        h.record_group([(a, Some(Value::Int(0))), (b, Some(Value::Float(0.5))), (Param::Solo(1), Some(Value::Int(0)))]);
        h.record(a, Some(Value::Int(1)), t + Duration::from_millis(10)); // not coalesced into the group
        assert_eq!(h.undo.len(), 3);
        h.undo.pop();
        let live = |p| Some(if p == a { Value::Int(1) } else { Value::Float(0.8) });
        assert_eq!(h.undo(live), Some(vec![(a, Value::Int(0)), (b, Value::Float(0.5))]), "untracked solo left out");
        assert_eq!(h.redo(live), Some(vec![(a, Value::Int(1)), (b, Value::Float(0.8))]));
    }
}
