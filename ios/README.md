# MacMischer Remote (iOS)

A native iPhone app that finds MacMischer on the local network (Bonjour, `_macmischer._tcp`) and
controls the pages of its web remote. Plan and milestones: [docs/IOS.md](../docs/IOS.md). The web
remote and its home-screen PWA keep working as before.

Status: I1. The app finds MacMischer, connects, handles the PIN, lists pages and shows a page's
strips as text. Faders arrive in I2.

## Build

Needs Xcode (with the iOS platform) and XcodeGen (`brew install xcodegen`).

```sh
cd ios
xcodegen                       # writes MacMischerRemote.xcodeproj (not committed)
open MacMischerRemote.xcodeproj
```

Or from the terminal:

```sh
xcodebuild -project MacMischerRemote.xcodeproj -scheme MacMischerRemote \
  -destination 'platform=iOS Simulator,name=iPhone 17' test
```

If `xcode-select -p` still shows the Command Line Tools, either run
`sudo xcode-select -s /Applications/Xcode.app/Contents/Developer` or prefix the commands with
`DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`.

## Try it without a mixer

The Simulator shares the Mac's network, so Bonjour works there:

```sh
cargo run -p xair-remote --example serve_mock   # announces "MacMischer mock" on port 8019
```

Then run the app in the Simulator: "MacMischer mock" shows up in the list.

## On your iPhone

Set your team under Signing & Capabilities (target MacMischerRemote), connect the phone, turn on
Developer Mode on it (Settings → Privacy & Security), and run. With a free Apple ID the install
expires after 7 days; TestFlight needs the Apple Developer Program.
