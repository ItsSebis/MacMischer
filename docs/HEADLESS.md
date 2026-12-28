# Headless host (Raspberry Pi)

`macmischer-headless` runs the web remote without the desktop app: a small computer next to the
mixer (a Raspberry Pi) keeps serving the iOS app and phones, with no screen or keyboard. It has no
Console, banks or MIDI; it only connects to the mixer, serves the remote (same protocol and network
announcement as the desktop app, see [REMOTE.md](REMOTE.md)) and updates itself.

Its admin page, behind a password, edits the remote settings (on/off, name in the app, port, PIN,
pages), picks the mixer and controls Updates.

## Install

On a Raspberry Pi with **64-bit** Raspberry Pi OS (Bookworm or newer; Pi 3, 4, 5, Zero 2 W):

```sh
curl -fsSL https://raw.githubusercontent.com/ItsSebis/MacMischer/main/tools/pi/install.sh | sudo bash
```

The script downloads the latest Release's `MacMischer-<ver>-linux-arm64-headless`, checks its
SHA-256 against GitHub's digest, creates the `macmischer` system user, installs the program to
`/opt/macmischer/`, asks for the admin password and starts the `macmischer` systemd service
([`tools/pi/macmischer.service`](../tools/pi/macmischer.service)). Running it again reinstalls and
keeps settings and password. To install a binary you built: `sudo tools/pi/install.sh <file>`.

Then open `http://<pi-address>:8080/` and sign in.

## Operation

| | |
|---|---|
| Admin page | `http://<pi>:8080/` (port: `admin_port` in the settings file, then restart) |
| Remote | `http://<pi>:8018/` by default; the iOS app finds it on its own |
| Settings | `/var/lib/macmischer/config.toml` (written by the admin page) |
| Admin password | `/var/lib/macmischer/password` (Argon2 hash); change it on the admin page or with `sudo macmischer-headless set-password` |
| Logs | `journalctl -u macmischer -f` |
| Stop / start | `sudo systemctl stop macmischer` / `start` |

**Mixer.** Empty address: the host searches the network and connects to the first X Air mixer that
answers. A typed address (`10.0.0.5`, or with `:port`) connects only there. Either way a mixer that
drops out is found again on its own.

**Pages.** Edit them on the admin page, or use *Import from a show file* with a show exported from
the desktop app (*Export show to file…*): its remote pages are added to the form.

**Updates.** The host checks GitHub 30 seconds after starting and every 6 hours. With *Install
updates automatically* on (the default), it installs a new Release while no remote client is
connected: it downloads the executable, checks the digest, replaces `/opt/macmischer/macmischer-headless`
(the old one stays as `macmischer-headless.old`) and exits; systemd starts the new version. *Install
now* does the same at once, clients or not. A failed automatic install is not retried for the same
version. Why the host may update without asking: [ADR 0003](adr/0003-headless-host-updates-itself.md).

To go back a version: `sudo systemctl stop macmischer`, move `macmischer-headless.old` over
`macmischer-headless`, start it again (and turn automatic updates off, or it updates again).

**Security.** The admin page and the remote are plain HTTP on the local network. Sessions are
random tokens in an HttpOnly, SameSite=Strict cookie that last 7 days or until the service restarts;
changing the password signs everyone out. Wrong passwords are answered after one second, one
attempt at a time. Changes are refused unless they come from the admin page itself (Origin check).

## Development

Try it on any computer, with the built-in fake mixer and a scratch folder:

```sh
cargo run -p macmischer-headless -- --dir /tmp/mm-host set-password
cargo run -p macmischer-headless -- --dir /tmp/mm-host --mock    # admin page on :8080
```

Updates are only installed by the 64-bit ARM Linux build running from a folder it can write to;
elsewhere they are announced on the admin page only.
