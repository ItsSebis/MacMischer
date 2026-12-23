# iOS app (plan)

A native iPhone app that finds MacMischer on whatever network the phone is on and controls it,
with no address to type or remember. It is a second client of the existing web remote: same
server, same port, same WebSocket protocol (docs/REMOTE.md), same pages, PINs and caps. The web
remote and its home-screen PWA stay fully supported and unchanged.

Status: I0–I4 built and merged (I0 #16, I1/I2 #17, I3 #18, I4 #20; CI #19, #22). The desktop side
shipped in v0.2.0. Since 2026-12-23 the app runs on a real iPhone (iOS 27.4), installed with
`ios/tools/install-device.sh` (free Apple ID: renew every 7 days). Device testing so far fixed page
switching and back navigation (#29), pull-down in Settings (#29) and choppy meters (#30).
Left: the rest of the device test table (network switches, PIN, cap, stereo meters, landscape,
background, denied permission), a test against a real XR18, and the TestFlight upload, which needs
an Apple Developer Program membership (steps in ios/README.md).

## Goals and non-goals

Goals:
- **Finds the laptop on any network**, by service discovery, and reconnects by itself when either
  device switches networks.
- **Parity with the web remote**: PIN, page list, faders with the page cap, mute, meters, the
  "no mixer" banner.
- **Feels native**: haptics at unity and at the cap, a screen that stays on while a page is open,
  and a reconnect that isn't visible when the network blips.

Non-goals (for now):
- Talking to the XR18 directly (the laptop stays the hub, with its Lock, caps and PINs).
- Use outside the local network (internet relay or WebRTC); see "Later".
- An App Store release; TestFlight or direct installs are enough to begin with.

## Shape

```text
iPhone app                                   Laptop: MacMischer
┌──────────────────────────┐                 ┌──────────────────────────────┐
│ Discovery                │  Bonjour browse │ xair-remote server (:8018)   │
│  BonjourBrowser ─────────┼────────────────▶│  announces _macmischer._tcp  │
│  SubnetScanner (fallback)┼── GET /api/info▶│  GET /api/info               │
│  KnownServers (by id)    │                 │                              │
│ RemoteClient             │  WebSocket /ws  │                              │
│  URLSessionWebSocketTask ┼────────────────▶│  auth / open / level / mute  │
│ AppModel (@Observable)   │◀────────────────┼  hello / pages / page /      │
│ Views (SwiftUI)          │                 │  state / meters / error      │
└──────────────────────────┘                 └──────────────┬───────────────┘
                                                            │ OSC/UDP
                                                          XR18
```

## Part 1: desktop changes (Rust, small)

All of these live in `crates/xair-remote`. The remote's on/off and port settings drive them.

### D1 Announce the service

- Service type `_macmischer._tcp`. The instance name is the computer's name ("Sebis MacBook"),
  made unique by the discovery protocol if two collide.
- Port: the remote's port (8018 by default; the `serve_mock` example uses 8019).
- TXT record:

  | Key | Value |
  |---|---|
  | `v` | protocol version, `1` |
  | `id` | a random server ID, created once and kept in prefs; stable across networks and renames |
  | `mixer` | the connected mixer's name, or empty |
  | `pin` | `1` if a PIN is required |

- Library: `mdns-sd` 0.23. `ServiceDaemon::new()` runs on its own thread.
  `ServiceInfo::new("_macmischer._tcp.local.", instance, host, ips, port, &txt[..])` with
  `.enable_addr_auto()`, so the announced addresses follow network changes by themselves.
  `register` announces it again whenever the mixer name or PIN flag changes, and `unregister` runs
  when the remote is switched off or its port changes. `shutdown` runs on exit.
- The library's host name must end in `.local.`. Use an internal one (`macmischer-<id>.local.`) so
  it never clashes with the computer's own name. It is never shown or typed anywhere.
- **Risk to check first:** that `mdns-sd` coexists with macOS's own Bonjour daemon (mDNSResponder)
  on port 5353. Verify with `dns-sd -B _macmischer._tcp` on the Mac and with the iOS app. If it
  misbehaves, register through Apple's `dns_sd` API on macOS instead (a small FFI or a crate),
  and keep `mdns-sd` for Windows and Linux.

### D2 `GET /api/info`

```json
{"app":"macmischer","v":1,"id":"7f3c…","name":"Sebis MacBook","mixer":"SEBIS-XR18","pin":true}
```

This is the subnet scan's way to recognise a MacMischer, and a cheap health check. It reveals
nothing beyond what the TXT record already announces.

### D3 `hello` grows `v` and `id`

`{"t":"hello","name":"SEBIS-XR18","pin":true,"v":1,"id":"7f3c…"}`. This is backward compatible:
the web page ignores unknown fields. It lets the app confirm it reached the server it expected,
even when that server now has a new IP.

Tests: a unit test that builds the `ServiceInfo` (type, TXT, port), `/api/info` in the existing e2e
test, and `hello` fields in the protocol tests. The real announcement is checked by hand with
`dns-sd`, because multicast in CI is unreliable.

## Part 2: the iOS app

### Project

- Folder `ios/` in this repo. The project is generated by **XcodeGen** from `ios/project.yml`. Only
  the yml and the sources are committed; `*.xcodeproj` is in `.gitignore`. That keeps diffs readable
  and avoids merge conflicts in project files.
- Swift 6, SwiftUI, iOS 17 or newer (for `@Observable`). No third-party dependencies: Network.framework
  and `URLSessionWebSocketTask` cover discovery and WebSockets.
- Bundle ID: `<reverse-domain>.macmischer.remote` (to be chosen).
- `Info.plist`:

  | Key | Value | Why |
  |---|---|---|
  | `NSLocalNetworkUsageDescription` | "Finds MacMischer on this network." | the local-network permission prompt |
  | `NSBonjourServices` | `["_macmischer._tcp"]` | required to browse that service type |
  | `NSAppTransportSecurity` → `NSAllowsLocalNetworking` | `true` | allows the unencrypted `ws://` to LAN addresses |

### Modules

```text
ios/MacMischerRemote/
├── App/            MacMischerRemoteApp.swift (entry, scene phase), AppModel.swift (@Observable)
├── Discovery/      BonjourBrowser.swift, SubnetScanner.swift, KnownServers.swift, Server.swift
├── Remote/         Messages.swift (Codable), RemoteClient.swift (WebSocket, reconnect), Throttle.swift
├── Views/          ServerListView, PinView, PagesView, PageView, FaderView, MeterView, Banner
└── Support/        Keychain.swift (PINs), Haptics.swift, NetworkMonitor.swift (NWPathMonitor)
ios/MacMischerRemoteTests/   message fixtures, model, throttle, scanner address math
```

### Discovery

1. **Bonjour (main path):** `NWBrowser(for: .bonjourWithTXTRecord(type: "_macmischer._tcp", domain: nil), using: .tcp)`.
   Each result becomes a `Server` with the `id`, name, mixer and PIN flag from its TXT record.
   To get an address the WebSocket can use, open a short `NWConnection` to the result's service
   endpoint and read the resolved host and port from the connection's path, then close it.
2. **Subnet scan (fallback):** starts if Bonjour finds nothing within 3 s, or from a "Scan
   network" button.
   - Take the phone's Wi-Fi IPv4 address and netmask (`getifaddrs`). Only scan a /24 or smaller;
     on larger networks just scan the phone's own /24, and say so.
   - Probe `GET http://<ip>:8018/api/info` (the default port) with a 400 ms timeout, 32 at a time. That's about 2 s
     for a /24.
   - Also try the ports remembered for known servers.
3. **Known servers:** saved by `id` with their name and last addresses. A known server goes to the
   top of the list, and the app auto-connects to it when it reappears under the same `id`,
   whatever its IP is now. **This is what makes switching networks seamless.**
4. **Permission:** the first browse triggers the system's local-network prompt. If it is denied, the
   browser reports a policy error instead of results. Show a screen explaining
   Settings → Privacy & Security → Local Network → MacMischer Remote, instead of an empty list.

### Connection (`RemoteClient`)

- `URLSessionWebSocketTask` to `ws://<host>:<port>/ws`. No `Origin` header is sent; the server already
  accepts clients without one (`origin_ok`).
- Messages are Codable structs for every message in docs/REMOTE.md, decoded by their `t` field.
  Unknown types are ignored, so the app keeps working against newer servers.
- PIN: sent automatically from the Keychain (saved per server `id`). A wrong PIN shows the PIN
  screen again, since the connection stays open for a retry.
- **Liveness:** a WebSocket ping every 5 s. Two missed pongs count as a lost connection.
- **Reconnect:** after a loss, retry with backoff (0.5, 1, 2, 4 s, at most 4 s). Keep the last page on
  screen, dimmed, with a "Reconnecting…" banner.
- **Network changes:** `NWPathMonitor` reports a new path (another Wi-Fi network, Wi-Fi off and on).
  Then: close the socket, restart Bonjour and reconnect to the same server `id` at whatever address
  it now has.
- **Background:** iOS suspends the socket in the background. On returning to the foreground,
  reconnect immediately and reopen the last page. No background modes are needed.

### Controls

- **Fader:** a vertical drag sets the 0..1 position directly. The visible range stops at the page's
  `max`, so the cap cannot be exceeded. The dB label comes from the server's `db`, and from the
  fader law (ported from `xair_proto::fader`) while dragging.
- **While a finger is on a fader:** that strip ignores incoming `state` updates (no jitter), and sends
  `level` at most every 33 ms, always the latest value (`Throttle`). One final `level` goes out on
  release.
- **Double tap:** 0 dB, or `max` if that is lower (as on the web page).
- **Haptics:** a light tick when passing 0 dB and a firmer one at the cap.
- **Mute:** a button per strip. In a bus page it is labelled the way the web page labels it, because
  muting there mutes the strip itself.
- **Meters:** a bar behind or beside each fader from `meters` (dBFS), with the same scale as the web
  page.
- **Stereo strips:** two meters, as described in the `meters` notes in REMOTE.md.
- **`connected:false`:** a banner "MacMischer has no mixer", and the controls are disabled.
- **Screen:** stays on while a page is open (`isIdleTimerDisabled`); a switch in the app's settings
  turns that off.

### Screens

1. **Servers:** discovered and known servers with mixer name, a PIN lock icon and online/offline
   state, plus a "Scan network" button. It skips itself when a known server is found.
2. **PIN:** a numeric field, saved to the Keychain on success.
3. **Pages:** the server's page list. It skips itself when there is exactly one page, or a last-used
   page.
4. **Page:** strips side by side (scrolling horizontally beyond about 6 in portrait), with the page
   name, its bus and the connection state in the toolbar. In landscape, all strips show.

## Testing

| Level | What |
|---|---|
| Rust | D1 `ServiceInfo` contents, D2 in the e2e test, D3 `hello` fields. |
| Swift unit | Decode every JSON example in docs/REMOTE.md, used as fixtures. Model updates (state while dragging, cap clamp, page switch). Throttle timing. Subnet address math (/24, /22, /16 → own /24). Reconnect backoff sequence. |
| Integration | The iOS Simulator shares the Mac's network, so Bonjour works there too: run `cargo run -p xair-remote --example serve_mock`, then the app in the simulator, connect, move faders, read the state back. |
| Device | Real iPhone + real MacMischer + XR18. Switch the Mac between two Wi-Fi networks mid-session and switch the phone, confirming the app reconnects by itself. Check PIN, cap, stereo meters, landscape, and returning from the background. Check what happens when local-network permission is denied. |
| Manual check of D1 | `dns-sd -B _macmischer._tcp` and `dns-sd -L "<instance>" _macmischer._tcp` on the Mac. |

## Milestones

| # | Content | Done when |
|---|---|---|
| I0 | Desktop D1–D3 | `dns-sd` lists the service with its TXT; `/api/info` and `hello` carry `id`; tests green |
| I1 | iOS skeleton: XcodeGen project, Bonjour list, connect, PIN, page list | Simulator connects to `serve_mock` and shows its pages |
| I2 | Page view parity: faders with cap, mute, meters, stereo, banner, haptics | Same behaviour as the web page against `serve_mock` and a real mixer |
| I3 | Robustness: known servers by `id`, reconnect, network switches, background, subnet scan, permission-denied screen | The device test table passes on a real iPhone |
| I4 | Polish and delivery: app icon (from `assets/icon/icon.svg`), settings, a CI job (`xcodegen` + `xcodebuild test` on a macOS runner), TestFlight | Installed through TestFlight; CI green |

I0 and I1 can start in parallel. Everything after I1 builds on the previous step.

## Risks and open questions

- **Bonjour blocked:** on networks that block devices from seeing each other (client isolation on
  some guest or corporate Wi-Fi), discovery fails. So does any LAN connection, including today's web
  remote. The subnet scan doesn't help there either.
- **`mdns-sd` next to mDNSResponder on macOS** (see D1): check this first, in I0.
- **Large networks** (/16 venue networks): the scan only covers the phone's /24. Bonjour is the real
  answer there.
- **Several Macs** running MacMischer: they're told apart by `id` and name; the list shows them all.
- **Apple account:** with a free Apple ID, apps installed from Xcode expire after 7 days. TestFlight
  needs the paid Apple Developer Program.

## Later

- **Use outside the local network:** a WebRTC data channel with a small signalling service (e.g. a
  Cloudflare Worker). Traffic stays direct on the local network once connected, but it needs internet
  at connect time.
- **Widgets or Lock Screen controls** for one favourite strip (mute and level). These need App
  Intents and a short-lived connection.
- **Direct XR18 control without the laptop:** a different product. It needs Apple's multicast
  entitlement for the mixer's broadcast discovery, or a typed IP.
