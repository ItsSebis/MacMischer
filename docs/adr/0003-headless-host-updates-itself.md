# The headless host installs Updates without asking

The desktop app installs an Update only after the Operator confirms (ADR 0001). The headless host on a Raspberry Pi has nobody in front of it: an Update that waits for a click would rarely be installed. So the host installs a new Release on its own, unless *Install updates automatically* is turned off on its admin page, and only while no remote client is connected, so it never restarts under someone using the remote mid-show.

Its Release asset is the bare executable (`MacMischer-<ver>-linux-arm64-headless`), checked against GitHub's digest like every asset (ADR 0001, same trust limits). The host replaces its own file, keeps the previous one as `.old`, and exits; systemd (`Restart=always`) starts the new version. This needs the program in a folder the service user can write (`/opt/macmischer`, owned by `macmischer`), which is why the service is not installed under `/usr`.

There is no automatic rollback: a version that fails to start keeps being restarted by systemd. Rolling back is a manual file move (docs/HEADLESS.md). Revisit if a bad Release ever reaches a host.
