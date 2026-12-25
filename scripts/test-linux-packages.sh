#!/usr/bin/env bash
# Test the packages without installing them or running any privileged cleanup.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
dist=$(realpath "${1:-dist}")
version=${2:-$(grep -m1 'version = ' "$root/Cargo.toml" | cut -d '"' -f 2)}
arch=$(dpkg --print-architecture 2>/dev/null || echo amd64)
case "$arch" in
    amd64) tar_arch=x86_64 ;;
    arm64) tar_arch=aarch64 ;;
    armhf) tar_arch=armv7l ;;
    *) tar_arch="$arch" ;;
esac
deb="$dist/memreduct_${version}_${arch}.deb"
tarball="$dist/memreduct-v${version}-linux-${tar_arch}.tar.gz"
[[ -f "$deb" ]] || { echo "Missing Linux package: $deb" >&2; exit 1; }
if (( EUID == 0 )); then
    echo "Run the package smoke test as a non-root user." >&2
    exit 1
fi
[[ $(dpkg-deb -f "$deb" Version) == "$version" ]]
depends=$(dpkg-deb -f "$deb" Depends)
[[ "$depends" == *"libc6 (>= "* ]] || { echo "The .deb is missing its versioned libc6 dependency." >&2; exit 1; }
[[ "$depends" == *passwd* && "$depends" == *mount* && "$depends" == *init-system-helpers* ]] || { echo "The .deb is missing groupadd, swap or systemd helper dependencies." >&2; exit 1; }
[[ "$depends" != *x11-utils* ]] || { echo "x11-utils must stay optional for minimal and Wayland-only systems." >&2; exit 1; }
[[ $(dpkg-deb -f "$deb" Suggests) == *x11-utils* ]] || { echo "The .deb should suggest x11-utils for XWayland always-on-top." >&2; exit 1; }

(cd "$dist" && sha256sum --strict --check SHA256SUMS.txt)
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
mkdir "$stage/deb" "$stage/tar"
dpkg-deb --extract "$deb" "$stage/deb"
dpkg-deb --control "$deb" "$stage/control"
tar -xzf "$tarball" -C "$stage/tar" --strip-components=1

for binary in memreduct memreduct-daemon memreduct-tray memreduct-gui; do
    test -x "$stage/deb/usr/bin/$binary"
    test -x "$stage/tar/bin/$binary"
    cmp "$stage/deb/usr/bin/$binary" "$stage/tar/bin/$binary"
done
cmp "$stage/deb/etc/systemd/system/memreduct.service" "$stage/tar/systemd/memreduct.service"
cmp "$stage/deb/usr/share/applications/memreduct.desktop" "$stage/tar/assets/memreduct.desktop"
sh -n "$stage/control/postinst"
sh -n "$stage/control/prerm"
sh -n "$stage/control/postrm"
bash -n "$stage/tar/install.sh"
bash -n "$stage/tar/uninstall.sh"
if grep -F 'target/release' "$stage/tar/install.sh"; then
    echo 'The standalone installer refers to the source build directory.' >&2
    exit 1
fi

python3 - "$stage" "$version" <<'PY'
import json
import socket as unix
from pathlib import Path
from subprocess import PIPE, STDOUT, Popen, TimeoutExpired, check_output, run
import os
import sys
from time import monotonic, sleep

stage = Path(sys.argv[1])
os.environ.update(HOME=str(stage), XDG_RUNTIME_DIR=str(stage))
binaries = stage / "deb/usr/bin"
cli = binaries / "memreduct"
assert check_output([cli, "--version"], text=True, timeout=5).strip() == f"memreduct {sys.argv[2]}"
metrics = json.loads(check_output([cli, "status", "--json"], timeout=5))
assert metrics["total_bytes"] > 0
for command in ([cli, "watch"], [binaries / "memreduct-tray"], [binaries / "memreduct-gui"]):
    invalid = run([*command, "--interval", "inf"], capture_output=True, timeout=5)
    assert invalid.returncode == 2 and b"--interval" in invalid.stderr, invalid

mock = stage / "mock.sock"
with unix.socket(unix.AF_UNIX) as server:
    server.bind(str(mock))
    server.listen()
    server.settimeout(5)
    with Popen([cli, "--lang", "en", "--socket", mock, "clean", "--swap"],
               stderr=PIPE, text=True, env={**os.environ, "PATH": ""}) as process:
        connection, _ = server.accept()
        with connection:
            connection.settimeout(5)
            assert json.loads(connection.makefile("rb").readline()) == {"type": "Clean", "payload": "swap"}
            connection.sendall(b'{"type":"Error","payload":"Insufficient headroom"}\n')
        _, error = process.communicate(timeout=5)
        assert process.returncode == 1 and "Insufficient headroom" in error, error
        assert "sudo" not in error and "root" not in error, error

socket = stage / "daemon.sock"
log_path = stage / "daemon.log"
with log_path.open("w") as log, Popen(
    [binaries / "memreduct-daemon", "--socket", socket], stdout=log, stderr=STDOUT
) as daemon:
    try:
        deadline = monotonic() + 5
        while not socket.exists() and daemon.poll() is None and monotonic() < deadline:
            sleep(0.02)
        assert socket.exists(), log_path.read_text()
        assert socket.stat().st_mode & 0o777 == 0o660
        reply = check_output([cli, "--lang", "en", "--socket", socket, "ping"], text=True, timeout=5)
        assert "PONG" in reply, reply
        with unix.socket(unix.AF_UNIX) as client:
            client.settimeout(5)
            client.connect(str(socket))
            with client.makefile("rb") as responses:
                for target in ("working_sets", "standby_list", "standby_priority0",
                               "modified_page_list", "system_file_cache"):
                    request = {"type": "Clean", "payload": target}
                    client.sendall(json.dumps(request).encode() + b"\n")
                    response = json.loads(responses.readline())
                    assert response["type"] == "Error" and target in response["payload"], response
                client.sendall(b'{"type":"Ping"}\n')
                assert json.loads(responses.readline())["type"] == "Pong"
    finally:
        if daemon.poll() is None:
            daemon.terminate()
        try:
            daemon.wait(timeout=5)
        except TimeoutExpired:
            daemon.kill()
            daemon.wait()
assert not socket.exists()
print(f"Linux packages {sys.argv[2]} passed extraction, CLI and daemon checks")
PY
