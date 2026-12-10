# Mem Reduct

<img src="assets/icon.svg" width="88" height="88" alt="Mem Reduct icon">

**Monitor RAM and swap, and reclaim memory on demand.** A Rust desktop app,
tray indicator, and CLI for Linux, inspired by
[henrypp/memreduct](https://github.com/henrypp/memreduct).

[Русский](README.ru.md) · [Downloads](https://github.com/anntr1k3/memreduct-linux-rs/releases/latest) · [Changelog](CHANGELOG.md) · [CI](https://github.com/anntr1k3/memreduct-linux-rs/actions/workflows/ci.yml)

## Download

Choose an x86-64 package in the **Assets** section of the
[latest release](https://github.com/anntr1k3/memreduct-linux-rs/releases/latest):

| Platform | File | How to start |
| --- | --- | --- |
| Ubuntu / Debian | `memreduct_*_amd64.deb` | Open the package or run `sudo apt install ./memreduct_VERSION_amd64.deb`, using the downloaded filename. |
| Linux with systemd | `*-linux-x86_64.tar.gz` | Extract the archive and run its `install.sh`. |

Verify the downloaded file against `SHA256SUMS.txt` from the same release:

```bash
sha256sum --check SHA256SUMS.txt
```

## Use Mem Reduct

Open the desktop window with `memreduct gui` or from the tray. The GUI and tray
support English and Russian. On Linux, the tray needs a desktop environment
or extension that supports StatusNotifierItem. Installing `x11-utils` is
optional: it lets the GUI keep "always on top" under XWayland, while
Wayland-only and minimal systems keep native Wayland support.

```bash
memreduct status         # Current RAM and swap usage
memreduct status --json  # Machine-readable snapshot
memreduct watch          # Live terminal view
memreduct ping           # Check whether the local daemon responds
memreduct clean --caches # Request cache cleanup
memreduct clean --swap   # Reset swap separately (Linux)
```

Monitoring does not need administrator rights. Cleanup is optional and can
slow workloads temporarily while caches are rebuilt. A drop in reported RAM
usage is not a measure of a performance gain.

## Settings

The GUI, tray, and CLI share `~/.config/memreduct/config.json`.


## Cleanup permissions

**Linux.** The systemd daemon allows root and members of `memreduct` to connect.
The installers add the installing user to that group on first install; sign out
and back in for tray/GUI cleanup to take effect. For any other account, run
`sudo usermod -aG memreduct USER`, or let the CLI, tray and GUI run a one-shot
elevated cleanup through `pkexec` (requires `polkit` and the installed polkit
policy). Full cleanup on Linux no longer resets swap; request
`memreduct clean --swap` explicitly.

Automatic cache cleanup runs in the tray, if enabled. It supports a timer
or RAM threshold and makes at most one automatic attempt per minute.

## Uninstall

**Ubuntu / Debian:** `sudo apt remove memreduct`. This stops and disables the
service; settings in your home directory are kept.

**Linux tar.gz:** run `sudo ./uninstall.sh` from the extracted bundle, then
remove the bundle directory. Settings in your home directory are kept.
Before switching from the `.deb` to the standalone installer, run
`sudo apt purge memreduct` to remove the package and its system configuration.

## Build from source

```bash
git clone https://github.com/anntr1k3/memreduct-linux-rs.git
cd memreduct-linux-rs
cargo build --locked --release --workspace
cargo test --locked --workspace
```

Use a current stable Rust toolchain. Building from source does not install
services. Linux packages are built for the host architecture (amd64 or arm64).
To build them locally, install `dpkg-dev`, then run
`bash scripts/package.sh` and `bash scripts/test-linux-packages.sh dist` as
a regular user. Starting with v1.2.0, official Linux packages are built on
Ubuntu 24.04; packages built locally can require newer system libraries.

See [LICENSE](LICENSE) (GPL-3.0-or-later).
