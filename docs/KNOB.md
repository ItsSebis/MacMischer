# Hardware volume knob (design)

A physical knob that controls one fader on the XR18, with no laptop or MacMischer running.
Example uses: a wall knob for a TV room or a lobby, or a musician's own monitor level.

Status: K1 (logic, terminal input, mock tests) is in PR #14; K2 (GPIO) and K3 not started. It depends on the reconnect hardening (PR #11), which the
knob reuses for a mixer that reboots or moves to a new IP.

## Shape

```text
rotary encoder ──GPIO──▶ xair-knob (Raspberry Pi) ──OSC/UDP──▶ XR18 ◀──OSC── MacMischer, phones, …
 A / B / push            quadrature decoder                     (changes are pushed to every
 status LED ◀──GPIO──    knob logic (dB steps, cap, mute)        /xremote client, so everyone
                         xair_core::Mixer (sync, keepalive,      stays in step)
                         coalescing, reconnect)
```

The knob is just another client of the mixer, like MacMischer or X Air Edit. It is not a client of
MacMischer. Because it reuses `xair-core`, the level is always read from the mixer's current state,
so a change made in MacMischer moves the knob's starting point too. There is no takeover jump,
because an encoder has no absolute position.

## Hardware

| Part | Choice | Notes |
|---|---|---|
| Computer | Raspberry Pi Zero 2 W | Has Wi-Fi, is enough for the full sync, and RPPAL supports it. A Pi 3, 4 or 5 also works. |
| Encoder | EC11-type rotary encoder with push switch (e.g. Bourns PEC11R or Alps EC11), 20–24 detents | Avoid bare KY-040 boards for a permanent install; their contacts bounce a lot. |
| Knob | any 6 mm D-shaft knob | |
| Status LED | one LED + 330 Ω | Off: no mixer. Blinking: syncing. On: ready. A flash on every refused turn. |
| Power | 5 V USB supply | Enable the read-only overlay filesystem so pulling the plug is safe. |
| Optional | WS2812 LED ring (12–24 LEDs) | Shows the level and mute. A later milestone. |

Wiring, using the internal pull-ups and active-low inputs:

| Signal | Pi pin |
|---|---|
| Encoder A | GPIO17 |
| Encoder B | GPIO27 |
| Encoder common (C) | GND |
| Push switch | GPIO22, other leg to GND |
| LED (via 330 Ω) | GPIO23 |

Optional: 10 nF from A and B to GND as an RC filter against contact bounce.

## Software

A new workspace crate, `crates/knob`, with the binary `xair-knob`:

```text
crates/knob/
├── src/main.rs     # config, find the mixer, wire the threads, signal handling
├── src/quad.rs     # pure quadrature decoder (Gray-code table → ±1 per detent)
├── src/knob.rs     # pure knob logic: detents + time → new level / mute / home
├── src/button.rs   # press / long press, decided on release
├── src/engine.rs   # runs the knob logic on xair_core::Mixer
├── src/gpio.rs     # RPPAL glue (Linux only, feature "gpio"; K2)
└── src/sim.rs      # dev input from the terminal: + / - / p / h and Enter
```

`rppal` is behind a `gpio` cargo feature that is only built on Linux. The crate therefore builds and
tests on macOS and Windows CI like the rest of the workspace.

### Encoder decoding (`quad.rs`)

- RPPAL calls `set_async_interrupt(Trigger::Both, None, …)` on A and B. Each edge sends the current
  (A, B) levels over a channel to the decoder thread.
- The decoder steps through a 16-entry Gray-code transition table. Invalid transitions, which come
  from bounce, are ignored, so it needs no time-based debounce.
- It emits ±1 per detent. That is 4 transitions per detent on most EC11 parts, but some have 2, so
  `transitions_per_detent` is in the config. A reversed knob is fixed with `reverse = true`.
- The push switch uses a 30 ms debounce on its interrupt (RPPAL's `debounce` argument).

### Knob logic (`knob.rs`, pure)

All steps work in dB through `xair_proto::fader`, not in raw fader position, so every click sounds
the same size anywhere on the scale.

```text
on detents(n, t)
  if mixer not Connected: refuse (LED flash), drop the turn
  cur  = state.fader_db(target)        // or the send level for a bus target
  step = n * step_db * accel(t)        // accel: ×1, ×2 below 60 ms between detents, ×4 below 25 ms
  if cur == -inf and n > 0: new = floor_db
  else new = clamp(cur + step, floor_db, max_db)
  if new <= floor_db and n < 0: new = -inf
  mixer.set(target, quantize(from_db(new)))

on short press: toggle mute (Param::On; for a bus send, toggle the send's mix on)
on long press (≥ 1 s): go to home_db
```

- Writes go through `Mixer::set`. That gives the existing ~15 ms coalescing (a fast spin sends only
  the latest value) and mirroring to linked pairs.
- The engine re-queries the target (level, and mute for a fader) every second while connected.
  This covers the still-unverified `/xremote` push (PROTOCOL.md marks it TBD): a change made
  elsewhere is the starting point of the next turn within a second, with no jump.
- A press on a send target (sends have no mute) drops the send to off and a second press restores
  it; turning in between takes over.
- Targets use the console's short names (`StripId::from_short`): a strip fader (`5`, `B3`, `LR`)
  or a send (`5 > B1`, `AUX > S2`).

### Configuration (`/etc/xair-knob.toml`)

```toml
mixer = "SEBIS-XR18"     # name to discover; or ip = "10.5.5.48"
target = "B3"             # bus 3; "5 > B1" = channel 5's send to bus 1; "LR" = main
step_db = 1.0
floor_db = -40.0          # one click below this = off
max_db = 0.0              # cap, like the web remote's max_db
home_db = -15.0           # long press
transitions_per_detent = 4
reverse = false
[pins]                    # BCM numbers
a = 17
b = 27
push = 22
led = 23
```

### Finding the mixer

Repeat `xair_core::discover` until a mixer with the configured name answers (or use the fixed IP).
Then `Mixer::connect`. After that, PR #11's recovery handles a mixer reboot, an IP change and the
socket going bad. There is no UI, so a mixer that is off just leaves the LED dark.

### Deployment

- Build: either `cargo zigbuild --release --target aarch64-unknown-linux-gnu -p xair-knob
  --features gpio` on the Mac, or `cargo build --release` on the Pi (slow on a Zero 2 W).
  Use 64-bit Raspberry Pi OS Lite.
- A systemd unit with `Restart=always` and `After=network-online.target`. The service user goes in
  the `gpio` group; it needs no root.
- Wi-Fi: join the same network as the mixer, or the mixer's own access point.
- Turn on the overlay file system (`raspi-config` → Performance → Overlay FS) once the config is
  final.
- Boot to ready takes roughly 20–40 s on a Pi, mostly the OS. The ESP32 variant below starts almost
  instantly, if that matters.

## Testing

| Level | What |
|---|---|
| Unit | `quad.rs`: forward and back sequences, bounce sequences that must not count, 2/4 transitions per detent. `knob.rs`: step sizes across the fader law segments, cap, floor ↔ -inf, acceleration, refusal while syncing, re-query after a pause. |
| Integration | `xair-mock`: turn → value arrives at the mock. A `console_set` change on the mock moves the knob's starting point. The mixer moves to a new address while the knob keeps working. |
| Dev | `cargo run -p xair-knob -- --mock`, typing `+` / `-` / `p` / `h` and Enter. |
| Hardware | A slow and a fast spin give no missed or extra steps. Push and long press work. Unplug the mixer and plug it back in. Pull the Pi's power. Use it at the same time as MacMischer and a phone. |

## Milestones

1. **K1, the logic** (no hardware): the crate, `quad.rs`, `knob.rs`, config, the mock test and
   `sim.rs`. Runs and is fully tested on the Mac.
2. **K2, the Pi**: `gpio.rs`, the systemd unit and deployment notes. Tried on a real encoder and a
   real XR18.
3. **K3, polish**: the LED ring (level and mute), a second knob or target, and showing the
   connection status with the LED.

## ESP32 variant

The same behaviour fits on an ESP32 (about €5, starts instantly, low power), but none of the Rust
code carries over unless esp-rs is used. It would mean writing by hand the OSC encoding, the
`/xremote` renewal, querying the fader and reconnecting. Choose it for many cheap knobs. Choose the
Pi for one robust knob that shares code and tests with MacMischer.

## Open questions

- How many clients the XR18 accepts at once (MacMischer, X Air Edit, phones and knobs). Check on
  hardware before planning several knobs.
- MacMischer's Lock is app-side and does not stop the knob. Should the knob read some shared lock
  state, or is "the knob's cap is its own safety" enough?
- Whether the full sync (all params) is worth it for a knob that needs about three. A lighter
  `xair-core` mode that syncs only chosen params would cut start time and traffic.
