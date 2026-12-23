#!/usr/bin/env bash
# Build the app and install it on a connected iPhone, signed with your own Apple team.
# The team comes from $TEAM, or from the single "Apple Development" certificate in your keychain,
# so nothing personal is committed and `xcodegen` can regenerate the project freely.
# With a free Apple ID the install works for 7 days; run this again to renew it.
#
# Usage: ios/tools/install-device.sh [device name or UDID]
set -euo pipefail
cd "$(dirname "$0")/.."
export DEVELOPER_DIR="${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}"

if [ -z "${TEAM:-}" ]; then
  subjects=$(security find-certificate -a -c "Apple Development" -p 2>/dev/null \
    | awk '/BEGIN/{c=""} {c=c $0 "\n"} /END/{printf "%s", c | "openssl x509 -noout -subject"; close("openssl x509 -noout -subject")}')
  TEAM=$(grep -oE 'OU *= *[A-Z0-9]{10}' <<< "$subjects" | grep -oE '[A-Z0-9]{10}$' | sort -u || true)
  if [ "$(wc -w <<< "$TEAM")" -ne 1 ]; then
    echo "Set TEAM to your Apple team ID (found: ${TEAM:-none}). Sign in under Xcode → Settings → Accounts first." >&2
    exit 1
  fi
fi

# Pick the phone: by name, CoreDevice ID or UDID if given, else the first physical iOS device.
LIST=$(mktemp)
xcrun devicectl list devices --quiet --json-output "$LIST" >/dev/null 2>&1 || true
PICK=$(jq -r --arg want "${1:-}" '[.result.devices[]?
    | select(.hardwareProperties.reality == "physical" and .hardwareProperties.platform == "iOS")
    | select($want == "" or .deviceProperties.name == $want or .identifier == $want or .hardwareProperties.udid == $want)
  ][0] // empty | "\(.identifier) \(.hardwareProperties.udid) \(.deviceProperties.developerModeStatus)"' "$LIST")
rm -f "$LIST"
[ -n "$PICK" ] || { echo "No iPhone found: connect it by cable (or pair it for Wi-Fi), unlock it and trust this Mac." >&2; exit 1; }
read -r DEVICE UDID DEVMODE <<< "$PICK"
if [ "$DEVMODE" != "enabled" ]; then
  echo "Turn on Developer Mode on the iPhone (Settings → Privacy & Security → Developer Mode), let it restart, then run this again." >&2
  exit 1
fi

xcodegen -q
xcodebuild -project MacMischerRemote.xcodeproj -scheme MacMischerRemote -configuration Release \
  -destination "id=$UDID" -derivedDataPath build \
  DEVELOPMENT_TEAM="$TEAM" -allowProvisioningUpdates -allowProvisioningDeviceRegistration -quiet build
APP=build/Build/Products/Release-iphoneos/MacMischerRemote.app
xcrun devicectl device install app --device "$DEVICE" "$APP"
echo "Installed. First launch: if iOS says the developer isn't trusted, allow it under Settings → General → VPN & Device Management."
