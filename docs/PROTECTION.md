# Protection features (plan)

Clip protection, ducking and feedback help, planned in the order they will be built. Status: P1 built
(not yet tried on hardware); P2–P6 plan only.

## The constraint behind every decision

MacMischer never touches audio. It sees `/meters/*` at about 20 Hz and the 100-band RTA, and it
reacts 50–150 ms late. So:

- **Anything that must act in time on audio is set up on the mixer** (compressor, gate in DUCK
  mode). MacMischer only configures it.
- **App-side logic advises or acts slowly**, and the operator stays in control. Every write is one
  undoable step, refused under Lock, and asked about first in Safe mode.

## Order

| # | Feature | Where it acts | Size | Depends on |
|---|---|---|---|---|
| P1 | Safety limiter on main LR | mixer | S | – |
| P2 | Ducking setup | mixer | S–M | gate key-source numbering verified |
| P3 | Gain-staging helper and clip markers | app (advice) → preamp gain | M | `/meters/2` scale verified |
| P4 | Ring-out assistant | app → bus/main PEQ | M–L | RTA band centres verified (sine sweep) |
| P5 | Live feedback suggestions | app (advice) → PEQ | M | P4 |
| P6 | Speech automix | app → level offset | L | an ADR first; may never be built |

---

## P1 Safety limiter on main LR

**Goal:** one action makes the main LR compressor act as a near-limiter, so a sudden peak cannot
slam the PA or the stream.

**What it writes** (all already modelled as `Param::Proc(Main, …)`):

| Param | Value |
|---|---|
| `DynOn` | 1 |
| `DynMode` | 0 (COMP) |
| `DynDet` | 0 (PEAK) |
| `DynRatio` | 11 (= 100:1, the top of the enum) |
| `DynThr` | -3 dB (configurable -12…0 dB) |
| `DynKnee` | 0 |
| `DynAttack` | 0 ms |
| `DynHold` | ~1 ms |
| `DynRelease` | ~150 ms |
| `DynMgain` | 0 dB |
| `DynMix` | 100 % |
| `DynAuto` | 0 |
| `DynFilterOn` | 0 |

**Behaviour:**
- New Action `ArmLimiter` / `DisarmLimiter` (no default key; it goes in the dynamics view and the
  command list).
- Arming saves the current main compressor settings. Disarming restores them, so the operator's own
  bus compression is not lost.
- As built, arming is not an undo step: disarming is its undo and restores all values at once. A
  hand edit of the shape (not the threshold) drops the saved settings.
- Safe mode asks first, Lock refuses.
- A **LIM** badge shows in the status bar while the main compressor has the limiter's shape (any
  threshold). It disappears if the operator edits any of the shape values.

**Honest limits:** it is not a brickwall. There is no lookahead, so the very first transient can
pass, and an ADC clip on an input is upstream of it.

**Tests:** a pure `limiter::plan(current) -> (writes, saved)`. A mock test that arm and disarm round-trip
the values. Lock and Safe mode refusal tests in `console.rs`.

**Open:** a gain-reduction readout probably lives in `/meters/5` (TBD in PROTOCOL.md). Check it on
hardware and show GR next to the badge if it does.

## P2 Ducking setup

**Goal:** "duck the music under the speech mic" in a few keys, done by the mixer's gate in real time.

**Flow:** select the strip to be ducked (e.g. the music channel), choose **Duck under…**, then pick
the trigger strip (the key source). Then:
- `GateOn` = 1, `GateMode` = 4 (DUCK)
- `GateKeySrc` = the trigger
- `GateThr` = -40 dB, `GateRange` = 10 dB (both adjustable)
- `GateAttack` = 10 ms, `GateHold` = 300 ms, `GateRelease` = 800 ms

It is one undo step, refused under Lock, and only for input channels (the gate exists only there).
The UI should state that ducking an input channel follows that channel into every bus it feeds.

**Prerequisite:** verify on hardware how `/gate/keysrc` numbers its sources (likely the same
numbering as the RTA source, 0 = self, then channels; unverified). Add a `keysrc_label()` next to
`rta_source_label()` in `meters.rs` once it is confirmed.

**Tests:** a pure plan function, a mock round-trip, refusal on non-channel strips.

**Status (2026-12-23):** built: `duck.rs` (plan, `ducked_under`), `Action::DuckUnder` (one undo step
via `History::record_group`, refused under Lock and off input channels), gate section: Key picker,
"Duck under…" menu, "Ducks under …" note. Mock-tested. Open: the key-source numbering on hardware
(see PROTOCOL.md), then a listen test with a real mic and music.

## P3 Gain-staging helper and clip markers

**Goal:** catch input clipping and badly staged gains at soundcheck, and make clips during the show
visible.

**Data:** `/meters/2` holds 16 preamp levels plus aux L/R. That is pre-fader and pre-processing,
which is what gain staging needs. Already subscribed, so it adds no traffic.

**Analyzer** (new pure module `crates/app/src/gainstage.rs`):
- For each input over a rolling window (soundcheck mode: until reset): peak, count of readings ≥
  -1 dBFS ("clips"), and the 95th-percentile level.
- Suggestion: bring the peak to about -12 dBFS, rounded to whole dB and limited to ±12 dB per
  suggestion. Make no suggestion while the input is silent (95th percentile below -60 dBFS).

**UI:**
- A **Gain check** panel lists each input's peak, clips and suggested change. **Apply** writes
  `Param::Gain` (headamp), as one undo step for all inputs applied together.
- Lock refuses it. Safe mode asks, because a gain change also changes every bus mix.
- During the show, a latched red clip marker on the strip header is cleared by clicking it or with a
  key (e.g. `c` clears all).

**Tests:** the analyzer on synthetic meter series (silent, steady, clipping, transient-only), the
suggestion limits, and Apply turned into one history step.

**Open:**
- Whether `/meters/2` values are dBFS peak or RMS, and how they relate to the preamp's clip LED.
  Measure with a test tone before choosing thresholds.
- How headamp gain maps on the wire (`Param::Gain` is a 0..1 float; the dB scale must be verified
  before suggestions are given in dB).

## P4 Ring-out assistant

**Goal:** at soundcheck, push a monitor (or the mains) until it rings; one key then notches the
ringing frequency on that bus.

**Flow:**
1. Pick the target bus or main. MacMischer points the RTA at it (`Param::RtaSource`) and shows the
   RTA window.
2. The operator raises the level until it rings.
3. The detector marks the peak: "ringing at ~2.5 kHz". Press **N** to notch, then pull the fader
   back.
4. Repeat. **Backspace** removes the last notch.

**Detector** (pure module `crates/app/src/feedback.rs`, also used by P5), applied to each RTA frame:
- Smooth each band (EMA, ~150 ms).
- Prominence = the band minus the median of its ±5 neighbours. Flag a band whose prominence is
  ≥ 12 dB and that is not falling, held for ≥ 300 ms.
- Estimate the frequency with a parabolic fit over the peak band and its two neighbours. The RTA is
  about 10 bands per octave, so the estimate matters.

**Notching:**
- Take a free band on the target's 6-band PEQ. Prefer bands that MacMischer created as notches, then
  bands with type PEQ and 0 dB gain.
- Set type 2 (PEQ), `f` = the estimate, `g` = -6 dB, `q` = 8. A second ring at the same frequency
  (±1/6 octave) deepens it to -9, then -12 dB.
- Record notch bands per show (in the show file), so a later run reuses them and does not touch the
  operator's own EQ bands.
- When all 6 bands are in use, refuse with a message. Never overwrite an operator band silently.

**Prerequisite:** verify the RTA band centres with a sine sweep. `rta_band_hz` is marked UNVERIFIED,
and a notch placed from wrong centres does more harm than none.

**Tests:**
- The detector on synthetic spectra: a single growing peak is flagged; a broad hump is not; a
  falling peak is not.
- The frequency estimate on known peaks.
- Band choice (free band, reuse, deepen, refuse when full).
- Extend `xair-mock` with `inject_rta_peak(band, db)` for an end-to-end test.

**Later option:** if the FX inserts become modelled (`/ch/NN/insert/*` is not yet), a GEQ inserted
on the bus would leave all six PEQ bands to the operator.

## P5 Live feedback suggestions

**Goal:** the same detector runs during the show on the current RTA source and **suggests**:
"Ringing at ~3.1 kHz on Bus 2. Press N to notch." It never notches by itself.

- Off by default; turned on per show.
- Higher bar than P4: prominence ≥ 15 dB and still rising, held ≥ 500 ms.
- Treat it as music, not feedback, if harmonics are present (peaks at 2× and 3× the frequency) or if
  the peak moves.
- Suggestions expire after 5 s. Pressing N acts exactly as in P4 (undoable, uses notch bands).

**Limit:** one RTA source at a time. It watches whatever the RTA is pointed at, usually the mains or
the loudest monitor.

## P6 Speech automix (parked)

Gain sharing over smoothed channel levels, applied as an offset on top of the operator's fader. It
reacts ~100 ms late, so the first syllable will sometimes be quiet. Before anything is built, an ADR
must decide:
- where the offset lives and how it relates to undo, scenes, Lock, MIDI soft takeover and the web
  remote;
- what the operator sees (a ghost marker on the strip);
- whether a fader write is acceptable at all, given the mixer echoes it to every client.

Until then, P2 ducking covers the common "music under speech" case.

## Shared work

- New Actions go through `Console` like all others, so Lock, Safe mode and undo apply.
- New glossary terms once built: **Safety limiter**, **Ducking**, **Ring-out**, **Notch band**.
- Hardware verification list, to run in one session with a test tone and a mic:
  - `/meters/2` scale and clip point
  - headamp gain scale
  - gate `keysrc` numbering
  - RTA band centres (sine sweep)
  - `/meters/5` contents (gain reduction?)
