//! The Console: applies operator [`Action`]s to the mixer under the Lock, Safe mode and undo
//! rules. It knows nothing about egui; the UI renders what it reports and feeds it Actions.
//!
//! Interface: [`Console::apply`] (Actions in, [`Outcome`] out) plus read-only accessors for the
//! state the UI draws. Actions that only toggle windows or move between banks (`SelectBank`,
//! `BankStep`, `Open*`, `SetView`) are handled by the app, not here.

use crate::actions::{nudge_fader, Action};
use crate::widgets::UNITY;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use xair_core::Mixer;
use xair_proto::{Param, Proc, SendTo, StripId, Value};

/// Fader/pan MIDI is ignored this long after a scene recall while the mixer re-reads its state.
const RESYNC: Duration = Duration::from_millis(600);

/// Read-only context the app owns and passes in on each call.
pub struct Env<'a> {
    /// The strips of the current bank, before linked pairs are folded into one.
    pub bank_strips: &'a [StripId],
    /// The bus of a bus-bound bank: the level controls then act on sends to it.
    pub level_bus: Option<SendTo>,
    pub safe_mode: bool,
    /// Threshold the safety limiter is armed with.
    pub limiter_thr_db: f32,
    pub now: Instant,
}

/// What applying Actions produced for the operator.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    /// Message to show; the last one wins.
    pub flash: Option<String>,
    /// A scene was recalled (the MIDI soft-takeover must re-arm).
    pub recalled: bool,
}

/// A preset load waiting for the operator's confirmation.
pub struct PendingLoad {
    pub strip: StripId,
    pub name: String,
    pub text: String,
}

/// Values overwritten by the last preset load (strip and linked partner), for "Undo preset".
struct PresetUndo {
    strips: Vec<StripId>,
    old: crate::ab::Snapshot,
}

pub struct Console {
    selected: StripId,
    /// Lock: only navigation, mutes, solo and the main fader respond.
    locked: bool,
    history: crate::history::History,
    ab: crate::ab::Ab,
    preset_undo: Option<PresetUndo>,
    pending_load: Option<PendingLoad>,
    recall_at: Option<Instant>,
    presets: Vec<String>,
    preset_dir: PathBuf,
    /// Main compressor settings the safety limiter replaced, restored on disarm.
    limiter_saved: Option<crate::ab::Snapshot>,
    /// Arming waits for the Safe-mode prompt.
    pending_limiter: bool,
}

impl Console {
    pub fn new(preset_dir: PathBuf) -> Console {
        Console {
            selected: StripId::Ch(1),
            locked: false,
            history: Default::default(),
            ab: Default::default(),
            preset_undo: None,
            pending_load: None,
            recall_at: None,
            presets: crate::presets::list(&preset_dir),
            preset_dir,
            limiter_saved: None,
            pending_limiter: false,
        }
    }

    pub fn selected(&self) -> StripId {
        self.selected
    }

    /// Select a strip directly; a pending preset confirmation for another strip is dropped.
    pub fn select(&mut self, s: StripId) {
        self.selected = s;
        if self.pending_load.as_ref().is_some_and(|p| p.strip != s) {
            self.pending_load = None;
        }
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    pub fn pending_load(&self) -> Option<&PendingLoad> {
        self.pending_load.as_ref()
    }

    pub fn cancel_pending_load(&mut self) {
        self.pending_load = None;
    }

    pub fn presets(&self) -> &[String] {
        &self.presets
    }

    /// The A/B slot loaded for the selected strip, if A/B was started for it.
    pub fn ab_active(&self) -> Option<crate::ab::Slot> {
        self.ab.active(self.selected)
    }

    /// "Undo preset" is available for the selected strip.
    pub fn preset_undo_available(&self) -> bool {
        self.preset_undo.as_ref().is_some_and(|u| u.strips.contains(&self.selected))
    }

    /// Disarming will put back the compressor settings the limiter replaced.
    pub fn limiter_restorable(&self) -> bool {
        self.limiter_saved.is_some()
    }

    pub fn pending_limiter(&self) -> bool {
        self.pending_limiter
    }

    pub fn cancel_pending_limiter(&mut self) {
        self.pending_limiter = false;
    }

    /// Within the settling window after a scene recall.
    pub fn resyncing(&self, now: Instant) -> bool {
        self.recall_at.is_some_and(|t| now.duration_since(t) < RESYNC)
    }

    /// Forget undo history, A/B slots and preset undo (mixer switched).
    pub fn reset(&mut self) {
        self.history.clear();
        self.ab.clear();
        self.preset_undo = None;
        self.limiter_saved = None;
        self.pending_limiter = false;
    }

    pub fn apply(&mut self, m: &Mixer, env: &Env, actions: impl IntoIterator<Item = Action>) -> Outcome {
        let mut out = Outcome::default();
        for a in actions {
            self.apply_one(m, env, a, &mut out);
        }
        out
    }

    fn apply_one(&mut self, m: &Mixer, env: &Env, a: Action, out: &mut Outcome) {
        let s = self.selected;
        if self.locked && !a.allowed_when_locked(s) {
            out.flash = Some("Locked — Ctrl/Cmd+L to unlock".into());
            return;
        }
        match a {
            Action::Set(p, v) => {
                invalidate_preset_undo(&mut self.preset_undo, p);
                self.invalidate_limiter(p);
                put(m, &mut self.history, p, v, env.now)
            }
            Action::Select(s) => {
                let leader = m.state().link_leader(s);
                self.select(leader);
            }
            Action::SelectPosition(n) => {
                let shown = m.state().display_strips(env.bank_strips);
                if let Some(s) = (n as usize).checked_sub(1).and_then(|i| shown.get(i)) {
                    self.select(*s);
                }
            }
            Action::StripStep(d) => {
                let strips = m.state().display_strips(env.bank_strips);
                if strips.is_empty() {
                    return;
                }
                let n = strips.len() as i32;
                let i = match strips.iter().position(|x| *x == s) {
                    Some(i) => (i as i32 + d).clamp(0, n - 1),
                    None if d < 0 => n - 1,
                    None => 0,
                };
                self.select(strips[i as usize]);
            }
            Action::Nudge(db) => {
                let p = Param::level(s, env.level_bus);
                let cur = m.state().get(p).and_then(Value::as_f32).unwrap_or(0.0);
                put(m, &mut self.history, p, Value::Float(nudge_fader(cur, db)), env.now);
            }
            Action::Unity => {
                let p = Param::level(s, env.level_bus);
                put(m, &mut self.history, p, Value::Float(UNITY), env.now);
            }
            Action::PanNudge(d) => {
                if s.has_pan() {
                    let v = (m.state().pan(s) + d).clamp(0.0, 1.0);
                    put(m, &mut self.history, Param::Pan(s), Value::Float(v), env.now);
                }
            }
            Action::ToggleMute => {
                let on = m.state().on(s);
                put(m, &mut self.history, Param::On(s), Value::Int(!on as i32), env.now);
            }
            Action::ToggleSolo => {
                let on = m.state().soloed(s);
                set_solo(m, s, !on);
            }
            Action::SetSolo(s, on) => set_solo(m, s, on),
            Action::RecallScene(i) => {
                self.recall_at = Some(env.now);
                self.reset();
                self.pending_load = None;
                m.load_snapshot(i);
                out.recalled = true;
                out.flash = Some(format!("Recalled scene {i}"));
            }
            Action::SaveScene(i, name) => {
                m.save_snapshot(i);
                m.set(Param::SnapName(i), Value::Str(name));
                say(out, format!("Saved scene {i}"));
            }
            Action::RenameScene(i, name) => m.set(Param::SnapName(i), Value::Str(name)),
            Action::ToggleLock => self.locked = !self.locked,
            Action::Undo => match self.history.undo(|p| m.state().get(p).cloned()) {
                Some(step) => {
                    for (p, v) in step {
                        m.set(p, v);
                    }
                    say(out, "Undo".into());
                }
                None => say(out, "Nothing to undo".into()),
            },
            Action::Redo => match self.history.redo(|p| m.state().get(p).cloned()) {
                Some(step) => {
                    for (p, v) in step {
                        m.set(p, v);
                    }
                    say(out, "Redo".into());
                }
                None => say(out, "Nothing to redo".into()),
            },
            Action::AbToggle | Action::AbSelect(_) => {
                let params = xair_proto::param::proc_params(s);
                if params.is_empty() {
                    say(out, "No processing on this strip".into());
                    return;
                }
                let Some(live) = proc_snapshot(&m.state(), [s], &params) else {
                    say(out, "A/B: mixer still syncing".into());
                    return;
                };
                let writes = match a {
                    Action::AbSelect(slot) => self.ab.select(s, slot, live),
                    _ => self.ab.toggle(s, live),
                };
                // Not recorded in undo: the A/B slots already make a swap reversible, and
                // undoing single values would desync the active slot.
                for (p, v) in writes {
                    invalidate_preset_undo(&mut self.preset_undo, p);
                    self.invalidate_limiter(p);
                    m.set(p, v);
                }
            }
            Action::PresetSave(name) => {
                let st = m.state();
                let captured = crate::presets::capture(s, |p| st.get(p).cloned());
                drop(st);
                let msg = match captured {
                    None => "Preset: nothing to save (no processing, or mixer still syncing)".to_string(),
                    Some(pr) => match crate::presets::save(&self.preset_dir, &name, &pr) {
                        Ok(n) => format!("Saved preset \"{n}\""),
                        Err(e) => e,
                    },
                };
                self.presets = crate::presets::list(&self.preset_dir);
                say(out, msg);
            }
            Action::PresetLoad(name) => {
                if let Some(msg) = self.load_preset(m, s, &name, false, env.safe_mode) {
                    say(out, msg);
                }
            }
            Action::PresetLoadConfirmed(name) => {
                // Only the prompt it answers: same strip and preset name, else ignore.
                let matches = self.pending_load.as_ref().is_some_and(|p| p.strip == s && p.name == name);
                if matches {
                    // Answered: the prompt closes even when the load itself fails.
                    self.pending_load = None;
                    if let Some(msg) = self.load_preset(m, s, &name, true, false) {
                        say(out, msg);
                    }
                }
            }
            Action::PresetRefresh => self.presets = crate::presets::list(&self.preset_dir),
            Action::PresetDelete(name) => {
                let msg = match crate::presets::delete(&self.preset_dir, &name) {
                    Ok(()) => format!("Deleted preset \"{name}\""),
                    Err(e) => format!("Cannot delete preset: {e}"),
                };
                self.presets = crate::presets::list(&self.preset_dir);
                say(out, msg);
            }
            Action::PresetUndo => {
                let msg = match self.preset_undo.take() {
                    Some(u) => {
                        for (p, v) in u.old {
                            m.set(p, v);
                        }
                        "Undid preset load".to_string()
                    }
                    None => "No preset to undo".to_string(),
                };
                say(out, msg);
            }
            Action::LimiterArm => self.arm_limiter(m, env, false, out),
            Action::LimiterArmConfirmed => {
                if std::mem::take(&mut self.pending_limiter) {
                    self.arm_limiter(m, env, true, out);
                }
            }
            Action::LimiterDisarm => self.disarm_limiter(m, env, out),
            Action::DuckUnder(trigger) => self.duck(m, s, trigger, out),
            // Window and bank navigation belongs to the app.
            Action::SelectBank(_)
            | Action::BankStep(_)
            | Action::OpenScenes
            | Action::OpenRouting
            | Action::OpenFx
            | Action::OpenRemote
            | Action::OpenSettings
            | Action::OpenRta
            | Action::OpenMidi
            | Action::SetView(_) => {}
        }
    }

    /// Load preset `name` onto `s`. Returns a flash message, or `None` when a confirmation
    /// prompt was queued instead.
    fn load_preset(&mut self, m: &Mixer, s: StripId, name: &str, confirmed: bool, safe: bool) -> Option<String> {
        let pr = match crate::presets::load(&self.preset_dir, name) {
            Ok(p) => p,
            Err(e) => return Some(e),
        };
        let pl = crate::presets::plan(&pr, s);
        if pl.writes.is_empty() {
            return Some("Preset has nothing for this strip".into());
        }
        let mismatch = crate::presets::needs_confirm(&pr, &pl, s);
        let target = {
            let st = m.state();
            format!("{} {}", s.short(), st.name(s)).trim().to_string()
        };
        if !confirmed && (mismatch || safe) {
            let mut text = format!("Load \"{name}\" onto {target}?");
            if mismatch {
                let kind = if pr.kind.is_empty() { "unknown" } else { pr.kind.as_str() };
                text += &format!("\nSaved from: {kind}; {} parameter(s) do not fit and will be skipped.", pl.skipped);
            }
            self.pending_load = Some(PendingLoad { strip: s, name: name.to_string(), text });
            return None;
        }
        self.pending_load = None;
        // The linked partner follows the leader on the mixer; remember its old values too.
        let (partner, old) = {
            let st = m.state();
            let partner = st.linked_partner(s);
            let params: Vec<Proc> = pl.writes.iter().filter_map(|(p, _)| if let Param::Proc(_, pr) = p { Some(*pr) } else { None }).collect();
            (partner, proc_snapshot(&st, std::iter::once(s).chain(partner), &params))
        };
        let Some(old) = old else {
            return Some("Preset: mixer still syncing".into());
        };
        // Direct writes (not `put`): one "Undo preset" instead of ~50 history steps.
        for (p, v) in &pl.writes {
            self.invalidate_limiter(*p);
            m.set(*p, v.clone());
        }
        self.preset_undo = Some(PresetUndo { strips: std::iter::once(s).chain(partner).collect(), old });
        Some(format!("Loaded \"{name}\" onto {target}: {} applied, {} skipped", pl.writes.len(), pl.skipped))
    }
}

impl Console {
    /// Changing the limiter's shape by hand makes the saved settings stale: restoring them later
    /// would throw away that edit.
    fn invalidate_limiter(&mut self, p: Param) {
        if crate::limiter::owns_shape(p) {
            self.limiter_saved = None;
        }
    }

    fn arm_limiter(&mut self, m: &Mixer, env: &Env, confirmed: bool, out: &mut Outcome) {
        let (armed, saved) = {
            let st = m.state();
            let armed = crate::limiter::is_armed(|p| st.get(p).cloned());
            (armed, proc_snapshot(&st, [StripId::Main], &crate::limiter::params()))
        };
        if armed {
            return say(out, "Safety limiter is already on".into());
        }
        let Some(saved) = saved else {
            return say(out, "Safety limiter: mixer still syncing".into());
        };
        if env.safe_mode && !confirmed {
            self.pending_limiter = true;
            return;
        }
        // Direct writes, not history: disarming is the undo, and it restores all of them at once.
        for (p, v) in crate::limiter::plan(env.limiter_thr_db) {
            m.set(p, v);
        }
        self.limiter_saved = Some(saved);
        let thr = env.limiter_thr_db.clamp(*crate::limiter::THR_RANGE.start(), *crate::limiter::THR_RANGE.end());
        say(out, format!("Safety limiter on: main LR, threshold {thr:.0} dB"));
    }

    fn duck(&mut self, m: &Mixer, s: StripId, trigger: StripId, out: &mut Outcome) {
        use crate::duck::{self, Refusal};
        let writes = match duck::plan(s, trigger) {
            Ok(w) => w,
            Err(Refusal::NotAChannel) => return say(out, "Ducking works on input channels (only they have a gate)".into()),
            Err(Refusal::BadTrigger) => return say(out, "Duck under another input channel".into()),
        };
        let (olds, target, key) = {
            let st = m.state();
            let olds: Vec<_> = writes.iter().map(|(p, _)| (*p, st.get(*p).cloned())).collect();
            (olds, st.name(s), st.name(trigger))
        };
        if olds.iter().any(|(_, v)| v.is_none()) {
            return say(out, "Ducking: mixer still syncing".into());
        }
        // One undo step for the whole setup.
        self.history.record_group(olds);
        for (p, v) in writes {
            m.set(p, v);
        }
        say(
            out,
            format!(
                "{target} ducks under {key}: gate DUCK, threshold {:.0} dB, {:.0} dB deep (trim them in Dynamics)",
                duck::THR_DB,
                duck::RANGE_DB
            ),
        );
    }

    fn disarm_limiter(&mut self, m: &Mixer, env: &Env, out: &mut Outcome) {
        let armed = crate::limiter::is_armed(|p| m.state().get(p).cloned());
        let msg = match (self.limiter_saved.take(), armed) {
            (Some(saved), true) => {
                for (p, v) in saved {
                    m.set(p, v);
                }
                "Safety limiter off: main compressor restored"
            }
            (Some(_), false) => "Main compressor was changed since the limiter went on; left as it is",
            (None, true) => {
                // Armed by a scene, another client or an earlier session: nothing saved to restore.
                put(m, &mut self.history, Param::Proc(StripId::Main, Proc::DynOn), Value::Int(0), env.now);
                "Safety limiter off: main compressor switched off (earlier settings unknown)"
            }
            (None, false) => "Safety limiter is not on",
        };
        say(out, msg.into());
    }
}

fn say(out: &mut Outcome, text: String) {
    out.flash = Some(text);
}

/// A later edit of a strip's processing (or a link change) makes the stored old values stale.
fn invalidate_preset_undo(undo: &mut Option<PresetUndo>, p: Param) {
    let stale = match p {
        Param::Proc(x, _) => undo.as_ref().is_some_and(|u| u.strips.contains(&x)),
        Param::ChLink(_) | Param::BusLink(_) => true,
        _ => false,
    };
    if stale {
        *undo = None;
    }
}

/// Current values of `params` on each of `strips`; `None` if any is not synced yet.
fn proc_snapshot(
    st: &xair_core::MixerState,
    strips: impl IntoIterator<Item = StripId>,
    params: &[Proc],
) -> Option<crate::ab::Snapshot> {
    let mut snap = Vec::new();
    for x in strips {
        for &pr in params {
            let q = Param::Proc(x, pr);
            snap.push((q, st.get(q)?.clone()));
        }
    }
    Some(snap)
}

/// Set a parameter, remembering its previous value for undo.
fn put(m: &Mixer, h: &mut crate::history::History, p: Param, v: Value, now: Instant) {
    let old = m.state().get(p).cloned();
    h.record(p, old, now);
    m.set(p, v);
}

/// Solo a strip; `Mixer::set` makes a linked partner follow.
fn set_solo(m: &Mixer, s: StripId, on: bool) {
    m.set(Param::Solo(s.solo_index()), Value::Int(on as i32));
}

#[cfg(test)]
mod tests {
    use super::*;
    use xair_core::{Status, Timing};
    use xair_mock::MockMixer;
    use xair_proto::Proc;

    const CH1: StripId = StripId::Ch(1);

    struct Rig {
        _mock: MockMixer,
        mixer: Mixer,
        console: Console,
        dir: tempfile::TempDir,
        now: Instant,
        safe: bool,
    }

    impl Rig {
        fn new() -> Rig {
            let mock = MockMixer::start();
            let timing = Timing {
                lost_after: Duration::from_millis(500),
                hello_every: Duration::from_millis(100),
                ..Timing::default()
            };
            let mixer = Mixer::connect_with(mock.addr(), timing);
            let end = Instant::now() + Duration::from_secs(5);
            while mixer.status() != Status::Connected {
                assert!(Instant::now() < end, "mock mixer did not connect");
                std::thread::sleep(Duration::from_millis(10));
            }
            let dir = tempfile::tempdir().unwrap();
            let console = Console::new(dir.path().to_path_buf());
            Rig { _mock: mock, mixer, console, dir, now: Instant::now(), safe: false }
        }

        fn run(&mut self, actions: Vec<Action>) -> Outcome {
            let strips = [CH1, StripId::Ch(2), StripId::Ch(3)];
            let env = Env {
                bank_strips: &strips,
                level_bus: None,
                safe_mode: self.safe,
                limiter_thr_db: crate::limiter::DEFAULT_THR_DB,
                now: self.now,
            };
            self.console.apply(&self.mixer, &env, actions)
        }

        fn fader(&self, s: StripId) -> f32 {
            self.mixer.state().fader(s)
        }

        fn hpf(&self) -> f32 {
            self.mixer.state().get(Param::Proc(CH1, Proc::Hpf)).and_then(Value::as_f32).unwrap()
        }
    }

    #[test]
    fn lock_refuses_all_but_mutes_navigation_and_main() {
        let mut r = Rig::new();
        r.run(vec![Action::ToggleLock]);
        assert!(r.console.locked());
        let before = r.fader(CH1);
        let out = r.run(vec![Action::Nudge(3.0)]);
        assert_eq!(out.flash.as_deref(), Some("Locked — Ctrl/Cmd+L to unlock"));
        assert_eq!(r.fader(CH1), before);
        r.run(vec![Action::ToggleMute]);
        assert!(!r.mixer.state().on(CH1), "mute still works while locked");
        r.run(vec![Action::Select(StripId::Main), Action::Nudge(-3.0)]);
        assert_eq!(r.console.selected(), StripId::Main);
        assert!(r.fader(StripId::Main) < 0.75, "main fader works while locked");
        let out = r.run(vec![Action::RecallScene(1)]);
        assert!(!out.recalled && out.flash.is_some());
    }

    #[test]
    fn undo_restores_and_a_drag_is_one_step() {
        let mut r = Rig::new();
        let start = r.fader(CH1);
        r.run(vec![Action::Set(Param::Fader(CH1), Value::Float(0.3))]);
        r.run(vec![Action::Set(Param::Fader(CH1), Value::Float(0.4))]); // same instant: coalesced
        assert_eq!(r.fader(CH1), 0.4);
        let out = r.run(vec![Action::Undo]);
        assert_eq!(out.flash.as_deref(), Some("Undo"));
        assert_eq!(r.fader(CH1), start);
        r.run(vec![Action::Redo]);
        assert_eq!(r.fader(CH1), 0.4);
        assert_eq!(r.run(vec![Action::Redo]).flash.as_deref(), Some("Nothing to redo"));
    }

    #[test]
    fn scene_recall_clears_history_and_opens_the_resync_window() {
        let mut r = Rig::new();
        r.run(vec![Action::Set(Param::Fader(CH1), Value::Float(0.3))]);
        assert!(!r.console.resyncing(r.now));
        let out = r.run(vec![Action::RecallScene(1)]);
        assert!(out.recalled);
        assert!(r.console.resyncing(r.now + Duration::from_millis(100)));
        assert!(!r.console.resyncing(r.now + Duration::from_millis(700)));
        assert_eq!(r.run(vec![Action::Undo]).flash.as_deref(), Some("Nothing to undo"));
    }

    #[test]
    fn preset_save_load_and_undo() {
        let mut r = Rig::new();
        let original = r.hpf();
        let out = r.run(vec![Action::PresetSave("t".into())]);
        assert_eq!(out.flash.as_deref(), Some("Saved preset \"t\""));
        assert_eq!(r.console.presets(), ["t".to_string()]);
        assert!(r.dir.path().read_dir().unwrap().count() > 0, "written into the injected dir");
        let p = Param::Proc(CH1, Proc::Hpf);
        r.run(vec![Action::Set(p, Value::Float(0.9))]);
        assert!((r.hpf() - 0.9).abs() < 1e-6 && (original - 0.9).abs() > 0.05);
        let out = r.run(vec![Action::PresetLoad("t".into())]);
        assert!(out.flash.unwrap().starts_with("Loaded \"t\""));
        assert!((r.hpf() - original).abs() < 0.02);
        assert!(r.console.preset_undo_available());
        r.run(vec![Action::PresetUndo]);
        assert!((r.hpf() - 0.9).abs() < 1e-6);
        assert!(!r.console.preset_undo_available());
    }

    #[test]
    fn safe_mode_asks_before_loading_and_selecting_elsewhere_drops_the_prompt() {
        let mut r = Rig::new();
        r.run(vec![Action::PresetSave("t".into())]);
        let p = Param::Proc(CH1, Proc::Hpf);
        r.run(vec![Action::Set(p, Value::Float(0.9))]);
        r.safe = true;
        let out = r.run(vec![Action::PresetLoad("t".into())]);
        assert_eq!(out.flash, None);
        assert_eq!(r.console.pending_load().map(|p| p.name.as_str()), Some("t"));
        assert!((r.hpf() - 0.9).abs() < 1e-6, "nothing written before confirming");
        r.run(vec![Action::Select(StripId::Ch(2))]);
        assert!(r.console.pending_load().is_none());
        r.run(vec![Action::Select(CH1), Action::PresetLoad("t".into()), Action::PresetLoadConfirmed("t".into())]);
        assert!(r.console.pending_load().is_none());
        assert!((r.hpf() - 0.9).abs() > 0.05, "confirmed load applied");
    }

    /// Rig with a saved preset "t" and the HPF moved away from it; Safe mode on.
    fn safe_rig_with_changed_hpf() -> Rig {
        let mut r = Rig::new();
        r.run(vec![Action::PresetSave("t".into())]);
        r.run(vec![Action::Set(Param::Proc(CH1, Proc::Hpf), Value::Float(0.9))]);
        r.safe = true;
        r
    }

    #[test]
    fn confirming_without_a_pending_prompt_writes_nothing() {
        let mut r = safe_rig_with_changed_hpf();
        r.run(vec![Action::PresetLoadConfirmed("t".into())]);
        assert!((r.hpf() - 0.9).abs() < 1e-6, "a load would have moved the HPF back");
        assert!(r.console.pending_load().is_none());
        assert!(!r.console.preset_undo_available());
    }

    #[test]
    fn a_failed_confirmed_load_still_closes_the_prompt() {
        let mut r = safe_rig_with_changed_hpf();
        r.run(vec![Action::PresetLoad("t".into())]);
        assert!(r.console.pending_load().is_some());
        for f in r.dir.path().read_dir().unwrap() {
            std::fs::remove_file(f.unwrap().path()).unwrap();
        }
        let out = r.run(vec![Action::PresetLoadConfirmed("t".into())]);
        assert!(out.flash.is_some(), "the failure is reported");
        assert!(r.console.pending_load().is_none());
    }

    #[test]
    fn confirming_a_different_preset_name_writes_nothing() {
        let mut r = safe_rig_with_changed_hpf();
        r.run(vec![Action::PresetLoad("t".into())]);
        r.run(vec![Action::PresetLoadConfirmed("other".into())]);
        assert!((r.hpf() - 0.9).abs() < 1e-6);
        assert_eq!(r.console.pending_load().map(|p| p.name.as_str()), Some("t"), "unrelated prompt left alone");
    }

    #[test]
    fn confirming_after_the_selection_moved_writes_nothing_to_the_new_strip() {
        let mut r = safe_rig_with_changed_hpf();
        let ch2 = Param::Proc(StripId::Ch(2), Proc::Hpf);
        let before = r.mixer.state().get(ch2).cloned();
        r.run(vec![Action::PresetLoad("t".into())]);
        r.run(vec![Action::Select(StripId::Ch(2)), Action::PresetLoadConfirmed("t".into())]);
        assert_eq!(r.mixer.state().get(ch2).cloned(), before);
        assert!((r.hpf() - 0.9).abs() < 1e-6);
        assert!(!r.console.preset_undo_available());
        assert!(r.console.pending_load().is_none(), "moving the selection already dropped the prompt");
    }

    #[test]
    fn confirming_after_a_scene_recall_writes_nothing() {
        let mut r = safe_rig_with_changed_hpf();
        r.run(vec![Action::PresetLoad("t".into())]);
        r.run(vec![Action::RecallScene(1)]);
        assert!(r.console.pending_load().is_none());
        let after_recall = r.hpf();
        r.run(vec![Action::PresetLoadConfirmed("t".into())]);
        assert_eq!(r.hpf(), after_recall);
        assert!(!r.console.preset_undo_available());
    }

    #[test]
    fn a_normal_confirm_loads_and_undo_preset_restores() {
        let mut r = safe_rig_with_changed_hpf();
        let original_after_save = r.hpf();
        r.run(vec![Action::PresetLoad("t".into())]);
        let out = r.run(vec![Action::PresetLoadConfirmed("t".into())]);
        assert!(out.flash.unwrap().starts_with("Loaded \"t\""));
        assert!((r.hpf() - 0.9).abs() > 0.05);
        r.run(vec![Action::PresetUndo]);
        assert!((r.hpf() - original_after_save).abs() < 1e-6);
    }

    #[test]
    fn ab_swaps_processing_without_touching_undo() {
        let mut r = Rig::new();
        let p = Param::Proc(CH1, Proc::Hpf);
        let a = r.hpf();
        assert_eq!(r.console.ab_active(), None);
        r.run(vec![Action::AbToggle]); // starts A/B on slot A, no writes
        assert_eq!(r.console.ab_active(), Some(crate::ab::Slot::A));
        r.run(vec![Action::Set(p, Value::Float(0.9))]);
        r.run(vec![Action::AbToggle]); // to B: B was captured equal to A's original
        assert_eq!(r.console.ab_active(), Some(crate::ab::Slot::B));
        assert!((r.hpf() - a).abs() < 1e-6);
        r.run(vec![Action::AbToggle]); // back to A: A got the edited value saved
        assert!((r.hpf() - 0.9).abs() < 1e-6);
    }

    #[test]
    fn select_position_zero_is_a_noop() {
        let mut r = Rig::new();
        r.run(vec![Action::Select(StripId::Ch(2))]);
        r.run(vec![Action::SelectPosition(0)]);
        assert_eq!(r.console.selected(), StripId::Ch(2));
    }

    #[test]
    fn select_position_counts_a_linked_pair_as_one() {
        let mut r = Rig::new();
        r.run(vec![Action::Set(Param::ChLink(1), Value::Int(1))]);
        r.run(vec![Action::SelectPosition(2)]);
        assert_eq!(r.console.selected(), StripId::Ch(3));
        r.run(vec![Action::SelectPosition(1)]);
        assert_eq!(r.console.selected(), CH1);
    }

    #[test]
    fn undo_after_ab_swaps_restores_the_set_values() {
        let mut r = Rig::new();
        let start = r.fader(CH1);
        let a = r.hpf();
        r.run(vec![Action::Set(Param::Fader(CH1), Value::Float(0.3))]);
        r.now += Duration::from_secs(1); // separate history steps
        r.run(vec![Action::AbToggle]);
        r.run(vec![Action::Set(Param::Proc(CH1, Proc::Hpf), Value::Float(0.9))]);
        r.run(vec![Action::AbToggle]); // to B
        r.run(vec![Action::AbToggle]); // back to A
        assert!((r.hpf() - 0.9).abs() < 1e-6);
        r.run(vec![Action::Undo]);
        assert!((r.hpf() - a).abs() < 1e-6, "first undo reverts the Set, not an A/B write");
        assert_eq!(r.fader(CH1), 0.3);
        r.run(vec![Action::Undo]);
        assert_eq!(r.fader(CH1), start, "second undo reverts the earlier Set");
        assert_eq!(r.run(vec![Action::Undo]).flash.as_deref(), Some("Nothing to undo"));
    }

    #[test]
    fn limiter_arms_and_disarm_restores() {
        let mut r = Rig::new();
        let main = |p| Param::Proc(StripId::Main, p);
        r.run(vec![Action::Set(main(Proc::DynRatio), Value::Int(3))]);
        let armed = |r: &Rig| crate::limiter::is_armed(|p| r.mixer.state().get(p).cloned());
        assert!(!armed(&r));
        let out = r.run(vec![Action::LimiterArm]);
        assert_eq!(out.flash.as_deref(), Some("Safety limiter on: main LR, threshold -3 dB"));
        assert!(armed(&r) && r.console.limiter_restorable());
        assert_eq!(r.run(vec![Action::LimiterArm]).flash.as_deref(), Some("Safety limiter is already on"));
        // A threshold trim keeps it armed and restorable.
        r.run(vec![Action::Set(main(Proc::DynThr), Value::Float(0.9))]);
        assert!(armed(&r) && r.console.limiter_restorable());
        let out = r.run(vec![Action::LimiterDisarm]);
        assert_eq!(out.flash.as_deref(), Some("Safety limiter off: main compressor restored"));
        assert_eq!(r.mixer.state().get(main(Proc::DynRatio)), Some(&Value::Int(3)));
        assert!(!armed(&r) && !r.console.limiter_restorable());
    }

    #[test]
    fn ducking_sets_the_gate_and_undoes_in_one_step() {
        let mut r = Rig::new();
        let music = StripId::Ch(3);
        let gate = |r: &Rig, p| r.mixer.state().get(Param::Proc(music, p)).cloned();
        let before: Vec<_> = crate::duck::plan(music, CH1).unwrap().iter().map(|(p, _)| r.mixer.state().get(*p).cloned()).collect();
        r.console.select(music);
        let out = r.run(vec![Action::DuckUnder(CH1)]);
        assert!(out.flash.as_deref().is_some_and(|f| f.contains("ducks under")), "{:?}", out.flash);
        assert_eq!(gate(&r, Proc::GateMode), Some(Value::Int(crate::duck::MODE_DUCK)));
        assert_eq!(gate(&r, Proc::GateOn), Some(Value::Int(1)));
        assert_eq!(crate::duck::ducked_under(music, |p| r.mixer.state().get(p).cloned()), Some(CH1));
        r.run(vec![Action::Undo]);
        let after: Vec<_> = crate::duck::plan(music, CH1).unwrap().iter().map(|(p, _)| r.mixer.state().get(*p).cloned()).collect();
        assert_eq!(after, before, "one undo puts the whole gate back");
    }

    #[test]
    fn ducking_is_refused_off_channels_and_when_locked() {
        let mut r = Rig::new();
        r.console.select(StripId::Bus(1));
        let out = r.run(vec![Action::DuckUnder(CH1)]);
        assert_eq!(out.flash.as_deref(), Some("Ducking works on input channels (only they have a gate)"));
        r.console.select(CH1);
        assert_eq!(r.run(vec![Action::DuckUnder(CH1)]).flash.as_deref(), Some("Duck under another input channel"));
        r.console.select(StripId::Ch(2));
        r.run(vec![Action::ToggleLock]);
        r.run(vec![Action::DuckUnder(CH1)]);
        assert_ne!(r.mixer.state().get(Param::Proc(StripId::Ch(2), Proc::GateMode)), Some(&Value::Int(crate::duck::MODE_DUCK)));
    }

    #[test]
    fn limiter_shape_edit_drops_the_restore() {
        let mut r = Rig::new();
        r.run(vec![Action::LimiterArm]);
        r.run(vec![Action::Set(Param::Proc(StripId::Main, Proc::DynRatio), Value::Int(5))]);
        assert!(!r.console.limiter_restorable());
        let out = r.run(vec![Action::LimiterDisarm]);
        assert_eq!(out.flash.as_deref(), Some("Safety limiter is not on"));
        assert_eq!(r.mixer.state().get(Param::Proc(StripId::Main, Proc::DynRatio)), Some(&Value::Int(5)));
    }

    #[test]
    fn limiter_armed_elsewhere_is_switched_off_undoably() {
        let mut r = Rig::new();
        r.run(vec![Action::LimiterArm]);
        r.run(vec![Action::RecallScene(1)]); // forgets the saved settings, like a scene that has the limiter
        assert!(!r.console.limiter_restorable());
        let on = Param::Proc(StripId::Main, Proc::DynOn);
        let out = r.run(vec![Action::LimiterDisarm]);
        assert_eq!(out.flash.as_deref(), Some("Safety limiter off: main compressor switched off (earlier settings unknown)"));
        assert_eq!(r.mixer.state().get(on), Some(&Value::Int(0)));
        r.run(vec![Action::Undo]);
        assert_eq!(r.mixer.state().get(on), Some(&Value::Int(1)));
    }

    #[test]
    fn limiter_asks_in_safe_mode_and_is_refused_when_locked() {
        let mut r = Rig::new();
        let armed = |r: &Rig| crate::limiter::is_armed(|p| r.mixer.state().get(p).cloned());
        r.safe = true;
        let out = r.run(vec![Action::LimiterArm]);
        assert!(out.flash.is_none() && r.console.pending_limiter() && !armed(&r));
        r.console.cancel_pending_limiter();
        r.run(vec![Action::LimiterArmConfirmed]);
        assert!(!armed(&r), "a confirmation without a prompt does nothing");
        r.run(vec![Action::LimiterArm, Action::LimiterArmConfirmed]);
        assert!(armed(&r) && !r.console.pending_limiter());
        r.run(vec![Action::ToggleLock]);
        let out = r.run(vec![Action::LimiterDisarm]);
        assert_eq!(out.flash.as_deref(), Some("Locked — Ctrl/Cmd+L to unlock"));
        assert!(armed(&r));
    }
}
