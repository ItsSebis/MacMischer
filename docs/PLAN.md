# MacMischer — Rust control app for Behringer XR18 — Plan

> Progress file, kept current across sessions. On resume: read **Status**, then continue at the first unchecked milestone.

## Status
- [x] Requirements gathered (3 rounds, 2026-11-20) — see Decisions
- [x] Architecture + milestones written
- [x] User approval (2026-11-20)
- [x] M0 Scaffold (2026-11-20): workspace builds, 3 fader-law tests pass, clippy clean, dark window launches
- [x] M1 Protocol spike (2026-11-20): see docs/PROTOCOL.md
- [x] M2 Core (2026-11-20): proto model + xair-core + xair-mock; 4 integration tests; hardware full sync 693 params in ~300 ms, meters 20 Hz
- [x] M3 Mixing UI (2026-11-20): strips, meter bridge, detail panel (gain/+48V/pan/sends), Main strip fixed right, bank tabs; verified on hardware (read-only)
- [x] M4 Keyboard + banks (2026-11-20): number entry w/ early commit, keymap, nudges, bank editor (rename/reorder/add/remove/bind to bus), monitor banks, help (?). Keyboard NOT yet tested by user
- [x] M5 Show files + connection UX (2026-11-20): Show menu (open/new/copy/import banks/rename/open folder), autosave 0.8 s after change + on exit, remembered mixer auto-connect, mixer picker, auto-retry while mixer off, Switch mixer menu
- [x] M6 Scenes & routing + safety → v1 (2026-11-20): scenes window (recall/save/rename, confirm), routing window (inputs analog/USB, USB sends, aux outs, Ultranet, main read-only), Safe/Simple mode, Lock (Ctrl/Cmd+L), README + cargo-bundle metadata. NOT verified on hardware: snapshot save/recall, routing writes (permission to change mixer routing was denied during probing; inferred enum codes flagged in PROTOCOL.md)
- [~] M7+ post-v1 — DONE: channel processing (2026-11-20: EQ view with draggable curve + low cut, gate/compressor view with transfer curves; keys v/e/c). DONE: web remote (2026-11-20). DONE: FX rack (2026-11-21, generic: type code + raw params, Ctrl/Cmd+F; names/scales unverified). DONE: undo/redo (2026-11-21, Ctrl/Cmd+Z/Y, app-side edits only, crates/app/src/history.rs). DONE: A/B, presets, MIDI, RTA overlay (M8). OPEN: FX type names + per-type param scales (needs hardware); hardware verification of RTA/MIDI/presets

## Context
Keyboard-first, fast, good-looking desktop app to control a Behringer XR18 (X Air) over the network.
Usability + performance over customisability (explicitly not a Mixing Station clone).
Main target: new MacBook (Apple Silicon); must also build/run on Windows and Linux (dev machine is Linux).
Real XR18 is always reachable during development.

## Decisions (from Q&A)
- **Use cases:** all — live FOH, monitor mixes, studio/recording, rehearsal/church/podcast.
- **UI stack:** `eframe`/`egui` with wgpu backend: GPU immediate-mode → smooth 60–120 fps meters, easy custom widgets (faders, meters, later EQ curve/RTA), one codebase for macOS/Win/Linux, good keyboard handling.
- **Input:** keyboard FIRST; trackpad/mouse; touch-friendly sizing; MIDI later (none owned yet → `Action` abstraction now so MIDI just maps to actions later).
- **Channel select:** type digits + auto-commit (~400 ms or Enter): `12` → ch 12. Prefixes: `a`=bus 1–6, `f`=FX return 1–4, `x`=FX send 1–4, `d`=DCA 1–4, `l`=main LR, `r`=aux in (`m`/`s` are mute/solo). Esc cancels.
- **Level keys:** ↑/↓ ±1 dB, Shift ±3 dB, Alt ±0.1 dB; ←/→ previous/next strip in bank (user feedback); pan on `,` `.` (`<` `>` coarse); `M` mute, `S` solo; `0` `0` = unity; scroll/drag with mouse.
- **Number keys per bank:** each bank chooses *bank position* (DEFAULT, user choice 2026-11-20: 3 = 3rd fader, shown as #3 under strips) or *mixer channel* (12 = Ch 12). Prefixed entries stay global.
- **Stereo links:** linked ch/bus pairs (`/config/chlink/1-2`, `/config/buslink/1-2`) show as one wide strip, two meters, one fader. Mixer mirrors linked fader/mute itself but doesn't echo to sender → `Mixer::set` mirrors locally + sends both; solo mirrored in app.
- **DCA editing:** inputs show D1–D4 assignment toggles; selecting a DCA shows a member grid (bitmask `/…/grp/dca`, bit0 = DCA1 — verified on hardware).
- **Fader banks:** user-defined, any mix of strips (inputs, aux in, FX returns, buses, DCAs, main), any order. Rotate with `[` / `]`, jump with F1–F12. A bank may be **bound to a bus** → its faders control sends to that bus (sends-on-fader monitor bank), shown with strong bus colour.
- **Layout:** top = detail panel of selected strip (v1: name/colour, gain, phantom, pan, sends, routing/tap; later gate/EQ/comp); middle = current bank strips with meters; fixed right area = buses + main; bottom = bank tabs. **Always-visible meter bridge** for all inputs + buses + main.
- **Look:** dark pro console — dark grey, coloured channel tags (mixer colours), bright meters, large readable numbers.
- **Safety:** selectable mode — *Simple* (no guards) or *Safe* (scene recall needs confirm keypress; Lock mode toggle allowing only main fader + mutes).
- **Connect:** auto-discover via broadcast, list mixers, remember last, auto-reconnect; manual IP fallback.
- **Storage:** banks/layout/keymap per **show file** (TOML), with "new show from template / import banks from other show". Global app prefs (last mixer, safety mode, recent shows) in OS config dir (`directories` crate).
- **v1 scope:** core mixing + scenes & routing. **Later:** channel processing (HPF/gate/EQ/comp), FX rack, RTA overlay, undo + A/B compare, offline show editing, channel preset library, MIDI (MCU + MIDI-learn).

## Protocol facts (verify each on hardware in M1 spike → docs/PROTOCOL.md)
- OSC over UDP, mixer port **10024**. Discovery: broadcast `/xinfo` → reply with IP, name, model, firmware.
- `/xremote` every <10 s to receive change pushes.
- Meters: `/meters/<n>` subscription, blob of int16 LE (1/256 dB), renew every <10 s.
- Addresses (X32-like): `/ch/NN/mix/fader|on|pan`, `/ch/NN/mix/MM/level`, `/ch/NN/config/name|color`, `/headamp/NN/gain|phantom`, `/rtn/aux/...`, `/rtn/N/...`, `/bus/N/...`, `/dca/N/...`, `/lr/...`, `/routing/...`, `/-snap/load|save|name`, `/-stat/solosw/NN`.
- Fader law (float 0..1 ↔ dB): ≥0.5: 40f−30; ≥0.25: 80f−50; ≥0.0625: 160f−70; else 480f−90; 0 = −∞.
- Full-state sync on connect by querying each address (paced); test whether `/node` bulk queries work on XR.

## Architecture
```
crates/
  xair-proto/   OSC encode/decode (rosc), typed address model, value conversions, meter parsing. Pure, unit-tested.
  xair-core/    Connection thread: UdpSocket, discovery, keepalives, initial sync, outgoing coalescing
                (latest-wins, ~50 Hz), MixerState, commands in / events out via crossbeam, repaint hook.
  xair-mock/    In-process fake XR18 for tests/offline UI dev.
  app/          eframe app: views, Action enum + keymap, digit-input state machine, show files, safety, theme.
```
- UI never blocks on network; optimistic updates; meters in separate latest-value buffer.
- Every input (key, mouse, later MIDI) → `Action` → single dispatcher.

## Milestones
- **M0 Scaffold:** workspace, `cargo test`/`clippy`, empty eframe window w/ dark theme.
- **M1 Protocol spike (hardware):** CLI `xair-probe` — discover, info, set/get fader, meters dump, `/node`, snapshots, routing. Findings → `docs/PROTOCOL.md`.
- **M2 Core:** xair-proto + xair-core + mock; full state sync; reconnect; tests against mock.
- **M3 Mixing UI:** strips, bus/main area, meter bridge, detail panel.
- **M4 Keyboard + banks:** digit selection, nudges, keymap, banks editor, bus-bound banks, rotation.
- **M5 Show files + connection UX.**
- **M6 Scenes & routing + safety** → **v1 release** (macOS `.app` via cargo-bundle, Linux/Windows builds).
- **Web remote (added 2026-11-20, user request):** the app serves a small web page so phones/tablets on the LAN control *selected* strips.
  - Inspiration only: ~/xrvol (Python TV-volume remote for DCA 2; buggy — do not copy). Keep its good ideas: per-control max cap (speaker protection), big touch targets, iPhone home-screen/PWA fullscreen, honest status ("mixer not responding"), never jump before first sync, don't overwrite a slider while dragging, real dB readout, muted = red.
  - Avoid its flaws: no polling (push via WebSocket from xair-core state), absolute values only (no relative/toggle races: mute sends the target value), one shared mixer connection (the app's), no hardcoded IP/channel, validate input, optional PIN, bind to LAN, origin check (CSRF).
  - Config in the show file: "remote pages" (name, list of strips or a bank, optional bus = personal monitor mix, per-strip max level, PIN). QR code in the app to open a page on a phone. Embedded server (axum + tokio on its own thread, or tiny_http + tungstenite).
- **M7+:** processing, FX, RTA, undo/A-B, offline editing, presets, MIDI.

## Verification
- Unit tests: OSC round-trip, address mapping, fader law, meter parsing, digit-input state machine, keymap, show files.
- Integration: xair-core vs xair-mock (sync, coalescing, reconnect).
- Hardware per milestone: app ↔ official X Air app sync both ways; meters; snapshot recall; latency <20 ms, 60 fps.
- Run on macOS + Linux each milestone; Windows build check before v1.

## Session log
- 2026-11-20: planning done, M0 done. Notes: egui/eframe 0.37 API = `App::ui(&mut self, ui, frame)`, `egui::Panel::top(..).show(ui, ..)`; eframe needs `x11`+`wayland` features on Linux with default-features off. Deps: rosc 0.11, toml 1, directories 6. Next: M1 probe CLI against real XR18.
- 2026-11-20: M1 done — probe CLI (cargo run -p xair-proto --bin xair-probe), findings in PROTOCOL.md. Next: M2 core.
- 2026-11-20: M2 done. Learned: Wi-Fi drops packets on query bursts → sliding-window sync (24 in flight, 250 ms retry ×3); headamp 17/18 have no phantom; DCA/LR have config/name+color. Hardware check: `cargo run -p xair-core --example sync_check -- 10.5.5.48` (read-only). Next: M3 mixing UI.
- 2026-11-20: M3 done. Run: `cargo run -p macmischer` (discovers), `-- --ip X`, `-- --mock`. Right area holds Main only (buses live in a bank; 7 fixed strips too wide on laptop). Solo index mapping in StripId::solo_index is UNVERIFIED — ask user to press solos in X Air app while listening. Screenshots on Wayland: `spectacle -b -n -a -o file.png`; kill app with `pkill -x macmischer` (NOT -f). Next: M4 keyboard + banks.
- 2026-11-20: M4 done. Number entry commits early when no longer number is possible (e.g. `2`, `a3`). Tab/Shift+Tab steps strips in bank; monitor bank → right strip shows that bus master + header banner. Don't inject keys with ydotool (could hit other windows) — ask user to test. Next: M5 show files + connection UX.
- 2026-11-20: User feedback round 1 → per-bank positional numbering, ←/→ strip stepping, bank editor fits screen + painted icons (default egui font lacks arrow glyphs: avoid ↑↓←→✕＋●), DCA assignment UI. Dev aid: MM_SHOW=editor|help|dca. Ideas offered: DCA spill bank, rename/colour strips.
- 2026-11-20: Buses + FX sends have grp/dca + grp/mute (verified); LR has none. Added mute-group membership + 4 mute-group masters (/config/mute/N) and phones/monitor level (/config/solo/level) in right column. Not yet handled: channel/bus stereo links (/config/chlink/1-2, /config/buslink/1-2).
- 2026-11-20: Stereo-linked pairs as wide strips (verified on hardware: 3-4, 5-6, 7-8, 9-10, 15-16, bus 3-4 linked). Next: M5.
- 2026-11-20: M5 done. Files: shows in data dir (`~/.local/share/macmischer/shows/*.toml`, macOS `~/Library/Application Support/MacMischer/shows`), prefs in config dir (`~/.config/macmischer/prefs.toml`). Keymap is not yet stored in show files (deferred until keymap editing exists). Next: M6 scenes, routing, safety.
- 2026-11-20: M6 done → v1 feature-complete. Open items before calling v1 released: user test of keyboard, scene recall/save, routing edits on hardware; solo index mapping; build .app on the MacBook. Next: M7 (processing, FX, RTA, undo, MIDI) on user's priority.
- 2026-11-20: Icon (assets/icon/icon.svg → `cargo run -p icon-gen`). Bank-position numbering default. Channel processing done; hardware-verified scales in PROTOCOL.md. Processing edits not yet exercised on hardware (read-only checks only). Next: user picks between FX rack / web remote / RTA / undo / MIDI.
- 2026-11-20: Web remote done: crate xair-remote (axum+WS, own tokio runtime), web/index.html client, settings window (Ctrl/Cmd+P) with QR + page editor; config in show file [remote]. Tested: 3 e2e tests (mock), Chrome against `cargo run -p xair-remote --example serve_mock` (port 8019). Not yet tested on a real phone / real mixer. Dev aid: isolate config with XDG_DATA_HOME/XDG_CONFIG_HOME when testing.
- 2026-11-21: FX rack window (crates/app/src/fx_view.rs): Param::FxType/FxPar (/fx/N/type, /fx/N/par/NN, 32 pars synced per slot). Mixer was unreachable, so type names and param scales are NOT verified: read `/fx/N/type` + `/fx/N/par/*` with xair-probe on hardware, then add a type-name table and per-type scales. Next: RTA overlay / undo / presets / MIDI on user's priority.

## M8 plan (2026-11-21): remaining post-v1 items, run sequentially (implementer subagent → Opus reviewer → fixes → commit)
1. **A/B compare** — per-strip snapshot of its processing params (`Param::Proc`) into slot A or B; toggle swaps by writing stored values; app-side only, keys in detail view, cleared on mixer switch. Reuses `history::put` so swaps are undoable.
2. **Presets** — save/load a strip's processing (HPF/EQ/gate/comp) as named TOML presets in the config dir; apply to any compatible strip (same block set); preset menu in EQ/dynamics views; respects lock/Safe mode.
3. **MIDI** — `midir` input thread → `Action`s (CC → fader/pan, note → mute/solo/scene); mapping stored in prefs (not show file); learn mode; feature must degrade cleanly with no MIDI device; pure mapping logic unit-tested.
4. **RTA overlay** — `/meters/4` (RTA, 100 bands) on the EQ view as a spectrum behind the curve; needs hardware to verify format (`/-prefs/rta/...` source select); parsing unit-tested against synthetic data, flagged unverified.
Rules for every step: `cargo test` + `cargo clippy --all-targets` clean, no hardware writes in tests, update README/PLAN, don't commit — the orchestrator commits after review.
- 2026-11-21: M8.2 Presets done (crates/app/src/presets.rs; Presets menu next to A/B; direct m.set writes + single "Undo preset"; key-source params excluded).
- 2026-11-21: M8.1 A/B compare done (crates/app/src/ab.rs, key `b`, A/B buttons in EQ/dynamics views). Opus review fixes: swaps bypass undo (m.set), slots cleared on scene recall/mixer switch, refuse while syncing / on strips without processing. Not fixed (low): slots not cleared when ChLink/BusLink changes.
- 2026-11-21: M8.2 Presets done (crates/app/src/presets.rs, Presets menu in EQ/dynamics views). Opus review fixes applied: value validation/clamping in plan(), confirm on kind mismatch/skips, preset-undo invalidation, name sanitising (NFD, reserved names), size cap. UI flows untested; unknown whether the mixer mirrors linked-strip proc writes.
- 2026-11-21: M8.3 MIDI done (crates/app/src/midi.rs pure mapping + midir device thread, midi_view.rs window, cargo feature `midi` default-on; `--no-default-features` builds). Mapping logic (parse, bindings, TOML, pickup, learn, reconnect plan) unit-tested. Caveats: no hardware/CoreMIDI device was available, so device connect/hotplug and the Learn UI are untested; MIDI scene recall is refused in Safe mode (no interactive confirm); CC fader law is linear in fader position (95 ~ unity) with default +6 dB cap; faders above their cap cannot be picked up (use mouse); relies on xair-core's coalesced Set for rate limiting (verified in conn.rs: pending map flushed per interval); Linux build needs ALSA headers.
- 2026-11-21: M8.3 MIDI committed after Opus review fixes (batch overlay for takeover, reset on config change, post-recall guard, learn hold, fader caps incl. linked strips, stale-message drop, lenient prefs). Untested with a real device.
- 2026-11-21: M8.4 RTA overlay done (meters::parse_rta, Mixer::set_rta_wanted, RTA toggle in EQ view; mock generates a moving spectrum). UNVERIFIED on hardware: blob layout, band centres, source select (`/-prefs/rta/source` not implemented; set on the mixer). Subscription only while EQ view shown with toggle on; toggle is session-only, reset on mixer switch. See PROTOCOL.md "RTA (TBD)".
- 2026-11-23: RTA verified on an XR18 (fw 1.19): blob layout confirmed (204 B = count + 100 i16); source is `/-stat/rta/source` 0..32 (31 = LR, 32 = MON), not `/-prefs/rta/source`. Added `Param::RtaSource`, auto-gain `rta.rs`, the RTA window (Ctrl/Cmd+T) and a resizable, remembered meter bridge. Band centres still unverified (needs a sine sweep). See PROTOCOL.md "RTA".
- 2026-12-21: Reconnect hardening (xair-core): when the mixer goes silent the socket is reopened; while it stays silent, every 5 s (`Timing::rediscover_every`) the socket is reopened again and the mixer searched for by name+model (`Rediscover`, default broadcast), switching to its new address (the app re-remembers it); the network thread restarts after a panic (`catch_unwind`, poison-tolerant locks) or a failed bind. Covered by mock tests; not yet tried on hardware across DHCP changes or sleep/wake.
- 2026-12-21: P1 Safety limiter (docs/PROTECTION.md): `limiter.rs` (shape, plan, armed check that ignores threshold trims), Console `LimiterArm`/`LimiterArmConfirmed`/`LimiterDisarm` (saves and restores the main compressor; Safe-mode prompt; refused when locked; a hand edit of the shape drops the restore; armed-by-scene disarm switches the compressor off, undoably), toggle in Main → Dynamics, LIM badge, threshold in Settings → Safety. Mock-tested; not tried on hardware, gain-reduction readout (`/meters/5`) still open.
- 2026-12-23: iOS I0 (docs/IOS.md): the web remote announces itself as `_macmischer._tcp` via `mdns-sd` (`xair-remote/src/announce.rs`; TXT v/id/mixer/pin, 120 s record TTL, re-announced every 2 s on change, withdrawn on stop and on app exit), `GET /api/info`, `hello` gains `v` and `id`; stable `remote_id` in prefs. Verified on macOS with `dns-sd -B/-L` next to mDNSResponder (browse, resolve, TXT, withdrawal on clean exit). Not yet checked on Windows/Linux or from an iPhone.
- 2026-12-23: P2 Ducking setup (docs/PROTECTION.md): `duck.rs`, `Action::DuckUnder` (one undo step: `History` now stores multi-parameter steps), Key picker and "Duck under…" in the gate section; `Proc::wire` shared with the limiter. Key-source numbering assumed (0 = SELF, 1..16 = Ch01..Ch16), UNVERIFIED on hardware.
