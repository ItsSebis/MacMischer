#!/usr/bin/env bash
# Installs the MacMischer headless host on a Raspberry Pi (64-bit Raspberry Pi OS) as a systemd
# service: downloads the latest Release, checks its digest, sets the admin password, starts it.
# Run again to reinstall; settings and password are kept.
#
#   curl -fsSL https://raw.githubusercontent.com/ItsSebis/MacMischer/main/tools/pi/install.sh | sudo bash
#
# Or with a binary you built: sudo tools/pi/install.sh path/to/macmischer-headless
set -euo pipefail

REPO=ItsSebis/MacMischer
DIR=/opt/macmischer
UNIT_URL="https://raw.githubusercontent.com/$REPO/main/tools/pi/macmischer.service"

[ "$(id -u)" -eq 0 ] || { echo "Run as root: sudo $0"; exit 1; }
[ "$(uname -m)" = aarch64 ] || { echo "Needs 64-bit ARM Linux (64-bit Raspberry Pi OS); this is $(uname -m)."; exit 1; }
command -v systemctl >/dev/null || { echo "Needs systemd."; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

if [ $# -ge 1 ]; then
  cp "$1" "$tmp/bin"
else
  echo "Looking up the latest release…"
  curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" -o "$tmp/release.json"
  # The asset name and digest, without needing jq.
  read -r url sha < <(python3 - "$tmp/release.json" <<'PY'
import json, sys
r = json.load(open(sys.argv[1]))
ver = r["tag_name"].lstrip("v")
a = next(a for a in r["assets"] if a["name"] == f"MacMischer-{ver}-linux-arm64-headless")
print(a["browser_download_url"], a["digest"].removeprefix("sha256:"))
PY
  )
  echo "Downloading $url"
  curl -fL --progress-bar "$url" -o "$tmp/bin"
  echo "$sha  $tmp/bin" | sha256sum -c --quiet || { echo "Checksum mismatch; nothing installed."; exit 1; }
fi

id macmischer >/dev/null 2>&1 || useradd --system --home-dir /var/lib/macmischer --shell /usr/sbin/nologin macmischer
install -d -o macmischer -g macmischer "$DIR"
install -o macmischer -g macmischer -m 0755 "$tmp/bin" "$DIR/macmischer-headless"
ln -sf "$DIR/macmischer-headless" /usr/local/bin/macmischer-headless

# Run from a checkout: use its unit file; piped from curl: fetch it.
src="${BASH_SOURCE[0]:-}"
if [ -f "$src" ] && [ -f "$(dirname "$src")/macmischer.service" ]; then
  cp "$(dirname "$src")/macmischer.service" /etc/systemd/system/macmischer.service
else
  curl -fsSL "$UNIT_URL" -o /etc/systemd/system/macmischer.service
fi
install -d -o macmischer -g macmischer -m 0700 /var/lib/macmischer

if [ ! -f /var/lib/macmischer/password ]; then
  echo "Choose the password for the admin page (at least 8 characters)."
  until macmischer-headless --dir /var/lib/macmischer set-password </dev/tty; do :; done
fi

systemctl daemon-reload
systemctl enable macmischer.service >/dev/null
systemctl restart macmischer.service

port=$(sed -n 's/^admin_port = //p' /var/lib/macmischer/config.toml 2>/dev/null || true)
echo
echo "MacMischer host is running. Admin page: http://$(hostname -I | awk '{print $1}'):${port:-8080}/"
echo "Logs: journalctl -u macmischer -f"
