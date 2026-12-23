#!/bin/sh
# Renders assets/icon/icon-ios.svg into the app's icon: 1024 px, opaque (the App Store refuses an
# icon with an alpha channel, even a fully opaque one). Needs rsvg-convert (brew install librsvg).
set -eu
cd "$(dirname "$0")/../.."
out=ios/MacMischerRemote/Assets.xcassets/AppIcon.appiconset/icon-1024.png
tmp=$(mktemp -d)
rsvg-convert -w 1024 -h 1024 -b '#16171a' assets/icon/icon-ios.svg -o "$tmp/icon.png"
# A round trip through BMP at 24 bits drops the alpha channel without touching the pixels.
sips -s format bmp "$tmp/icon.png" --out "$tmp/icon.bmp" >/dev/null
sips -s format png "$tmp/icon.bmp" --out "$out" >/dev/null
rm -r "$tmp"
sips -g hasAlpha -g pixelWidth "$out" | tail -2
