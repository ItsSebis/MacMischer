# MacMischer Remote (iOS)

A native iPhone app that finds MacMischer on the local network (Bonjour, `_macmischer._tcp`) and
controls the pages of its web remote. Plan and milestones: [docs/IOS.md](../docs/IOS.md). The web
remote and its home-screen PWA keep working as before.

Status: I2. The app finds MacMischer, connects, handles the PIN, lists pages, and opens a page
with faders, mutes and meters like the web page. Reconnecting and settings come in I3/I4.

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
  -destination 'platform=iOS Simulator,name=iPhone 18 Pro' test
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

Two environment variables skip the taps (Debug and Release alike; they do nothing unless set):
`MM_CONNECT=<server name>` connects as soon as that server shows up, `MM_PAGE=<index>` then opens
that page. From the command line:

```sh
SIMCTL_CHILD_MM_CONNECT="MacMischer mock" SIMCTL_CHILD_MM_PAGE=1 \
  xcrun simctl launch --terminate-running-process booted io.github.itssebis.macmischer.remote
```

## On your iPhone

Set your team under Signing & Capabilities (target MacMischerRemote), connect the phone, turn on
Developer Mode on it (Settings → Privacy & Security), and run. With a free Apple ID the install
expires after 7 days; TestFlight needs the Apple Developer Program.
