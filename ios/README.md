# MacMischer Remote (iOS)

A native iPhone app that finds MacMischer on the local network (Bonjour, `_macmischer._tcp`) and
controls the pages of its web remote. Plan and milestones: [docs/IOS.md](../docs/IOS.md). The web
remote and its home-screen PWA keep working as before.

Status: I3. The app finds MacMischer (Bonjour, or a scan of the local /24 when Bonjour finds
nothing), connects, handles the PIN, and opens pages with faders, mutes and meters like the web
page. It remembers servers by ID, connects to the last one by itself and goes straight to the page
left open; when the link drops (network change, Mac asleep, app in the background) it keeps the page
on screen and reconnects. I4 adds the icon, settings (screen on, connect automatically, haptics,
forget servers), a CI job and what a TestFlight upload needs; the upload itself waits for an Apple
Developer Program membership.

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

Environment variables for testing (Debug and Release alike; they do nothing unless set):
`MM_CONNECT=<server name>` connects as soon as that server shows up, `MM_PAGE=<index>` then opens
that page, and `MM_NO_BONJOUR=1` turns Bonjour off so only the subnet scan finds servers. From the
command line:

```sh
SIMCTL_CHILD_MM_CONNECT="MacMischer mock" SIMCTL_CHILD_MM_PAGE=1 \
  xcrun simctl launch --terminate-running-process booted io.github.itssebis.macmischer.remote
```

## CI

`.github/workflows/ci.yml` runs the `ios` job (XcodeGen, then `xcodebuild test` on the first
available iPhone simulator) for every pull request that touches `ios/`.

## Icon

`assets/icon/icon-ios.svg` (the desktop icon's tile, edge to edge) is rendered into the asset
catalog by `tools/make-icon.sh` (needs `brew install librsvg`). Rerun it after changing the SVG.

## On your iPhone

Sign in with your Apple ID once under Xcode → Settings → Accounts. Connect the phone, unlock it,
trust this Mac, and turn on Developer Mode (Settings → Privacy & Security). Then:

```sh
ios/tools/install-device.sh            # first connected iPhone; or pass a device name or UDID
```

It reads your team from your "Apple Development" certificate (or `TEAM=...`), so nothing personal
is committed and `xcodegen` can regenerate the project freely. With a free Apple ID the install
expires after 7 days (run it again to renew); TestFlight needs the Apple Developer Program.
Running from Xcode works too: set your team under Signing & Capabilities after each `xcodegen`.

## TestFlight

Needs the Apple Developer Program (paid, per year). Once enrolled:

1. In [App Store Connect](https://appstoreconnect.apple.com), create the app with the bundle ID
   `io.github.itssebis.macmischer.remote`.
2. Set your team under Signing & Capabilities, or `DEVELOPMENT_TEAM` in `project.yml`.
3. Upload, from Xcode (Product → Archive → Distribute App → TestFlight & App Store) or the terminal:

   ```sh
   xcodebuild -project MacMischerRemote.xcodeproj -scheme MacMischerRemote \
     -destination 'generic/platform=iOS' -archivePath build/Mixer.xcarchive archive
   xcodebuild -exportArchive -archivePath build/Mixer.xcarchive \
     -exportOptionsPlist ExportOptions.plist -exportPath build/export -allowProvisioningUpdates
   ```

   The export uploads straight to App Store Connect and numbers the build itself.
4. In App Store Connect → TestFlight, add yourself as an internal tester; the build shows up in the
   TestFlight app on the iPhone after Apple's processing (minutes).

The app already declares what an upload asks for: no non-exempt encryption
(`ITSAppUsesNonExemptEncryption`), a privacy manifest (`PrivacyInfo.xcprivacy`: no tracking, no data
collected, UserDefaults for its own settings) and the local-network usage text.
