#!/usr/bin/env bash
# Runs apt and systemctl as root inside a disposable systemd VM.
set -euo pipefail

if [[ $# -lt 2 || $# -gt 4 || ${1:-} != --disposable-vm ]] || (( EUID != 0 )); then
    echo "Usage in a disposable Ubuntu VM: sudo bash $0 --disposable-vm /path/to/memreduct.deb [/path/to/bundle.tar.gz [/path/to/v1.1.0.deb]]" >&2
    exit 2
fi
if [[ ${MEMREDUCT_LIFECYCLE_TEST:-} != 1 ]]; then
    if ! systemd-detect-virt --vm --quiet || [[ $(cat /proc/1/comm) != systemd ]]; then
        echo "This test requires a systemd VM; do not run it on the host." >&2
        exit 2
    fi
fi
if dpkg-query --status memreduct >/dev/null 2>&1 ||
    [[ $(systemctl show -p LoadState --value memreduct.service) != not-found ]]; then
    echo "This test requires a clean VM without Mem Reduct installed." >&2
    exit 2
fi

deb=$(realpath "$2")
[[ $(dpkg-deb -f "$deb" Package) == memreduct ]]
version=$(dpkg-deb -f "$deb" Version)
bundle=${3:+$(realpath "$3")}
legacy_deb=${4:+$(realpath "$4")}
stage=$(mktemp -d)
bundle_stage=''
tester="mr-smoke-$$"
installer="mr-installer-$$"
unit=memreduct.service
socket=/run/memreduct/memreduct.sock
user_created=false
installer_created=false
cleanup() {
    local rc=$?
    if (( rc != 0 )); then
        systemctl status "$unit" --no-pager || true
        journalctl -u "$unit" -n 40 --no-pager || true
    fi
    if "$installer_created"; then userdel "$installer" || true; fi
    if "$user_created"; then userdel "$tester" || true; fi
    rm -rf -- "$stage"
    if [[ -n "$bundle_stage" ]]; then rm -rf -- "$bundle_stage"; fi
    exit "$rc"
}
trap cleanup EXIT

chmod 755 "$stage"
dpkg-deb --raw-extract "$deb" "$stage/payload"
# Use a lower Debian revision with the same binaries to exercise package
# lifecycle hooks without running an older privileged daemon.
for iteration in 1 2; do
    sed -i "s/^Version:.*/Version: ${version}~smoke${iteration}/" "$stage/payload/DEBIAN/control"
    dpkg-deb --build --root-owner-group "$stage/payload" "$stage/previous${iteration}.deb" >/dev/null
done
cp "$deb" "$stage/current.deb"

install_package() {
    # apt copies local .deb archives into its cache; --no-download would leave
    # a relative cache pathname and make the install fail.
    apt-get -y install "$1"
    [[ $(dpkg-query -W -f='${Version}' memreduct) == "$2" ]]
}

wait_for_daemon() {
    local attempt
    for ((attempt = 0; attempt < 50; attempt++)); do
        if systemctl is-active --quiet "$unit" && /usr/bin/memreduct ping >/dev/null 2>&1; then
            return
        fi
        sleep 0.2
    done
    echo "The installed daemon did not respond on $socket." >&2
    return 1
}

echo 'Checking fresh install and daemon access…'
useradd -M -N "$installer"
installer_created=true
SUDO_USER="$installer" apt-get -y install "$stage/previous1.deb"
[[ $(dpkg-query -W -f='${Version}' memreduct) == "${version}~smoke1" ]]
if ! id -nG "$installer" | tr ' ' '\n' | grep -Fx memreduct >/dev/null; then
    echo 'Fresh install did not add the installing user to memreduct.' >&2
    exit 1
fi
# Simulate an administrator revoking access; upgrades must not restore it.
gpasswd -d "$installer" memreduct >/dev/null
systemctl is-enabled --quiet "$unit"
wait_for_daemon
[[ $(stat -c '%a:%U:%G' "$socket") == 660:root:memreduct ]]

useradd -M -N "$tester"
user_created=true
if runuser -u "$tester" -- /usr/bin/memreduct ping; then
    echo 'A user outside the memreduct group unexpectedly reached the daemon.' >&2
    exit 1
fi
usermod -aG memreduct "$tester"
runuser -u "$tester" -- /usr/bin/memreduct --lang en ping | grep -F PONG

echo 'Checking upgrade while the service is running…'
before=$(systemctl show -p MainPID --value "$unit")
install_package "$stage/previous2.deb" "${version}~smoke2"
systemctl is-enabled --quiet "$unit"
wait_for_daemon
after=$(systemctl show -p MainPID --value "$unit")
[[ "$after" != 0 && "$after" != "$before" ]]
runuser -u "$tester" -- /usr/bin/memreduct --lang en ping | grep -F PONG

echo 'Checking upgrade while the service is disabled…'
systemctl disable --now "$unit"
install_package "$stage/current.deb" "$version"
if id -nG "$installer" | tr ' ' '\n' | grep -Fx memreduct >/dev/null; then
    echo 'Upgrading restored group membership that an administrator removed.' >&2
    exit 1
fi
[[ $(systemctl is-enabled "$unit" 2>/dev/null || true) == disabled ]] || {
    echo 'Upgrading re-enabled a daemon that the administrator had disabled.' >&2
    exit 1
}
[[ $(systemctl is-active "$unit" || true) == inactive ]]
[[ ! -e "$socket" ]]

echo 'Checking removal of a running service…'
systemctl enable --now "$unit"
wait_for_daemon
if [[ -n "$bundle" ]]; then
    echo 'Checking that standalone scripts refuse to modify an installed Debian package…'
    bundle_stage=$(mktemp -d)
    tar -xzf "$bundle" -C "$bundle_stage" --strip-components=1
    for script in install.sh uninstall.sh; do
        if bash "$bundle_stage/$script" >"$stage/conflict.log" 2>&1 ||
            ! grep -F 'Debian package' "$stage/conflict.log"; then
            echo "Standalone $script did not reject the installed Debian package." >&2
            exit 1
        fi
    done
    [[ -z $(dpkg -V memreduct) ]]
    systemctl is-enabled --quiet "$unit"
    /usr/bin/memreduct --lang en ping | grep -F PONG
fi
apt-get -y purge memreduct
[[ $(systemctl show -p LoadState --value "$unit") == not-found ]]
[[ ! -e "$socket" ]]
[[ ! -e /usr/bin/memreduct && ! -e /usr/bin/memreduct-daemon ]]
getent group memreduct >/dev/null
echo "Linux package $version passed install, upgrade, access and purge checks."

if [[ -n "$bundle" ]]; then
    echo 'Checking the standalone bundle install and uninstall scripts…'
    gpasswd -d "$installer" memreduct >/dev/null 2>&1 || true
    (
        cd "$bundle_stage"
        SUDO_USER="$installer" bash install.sh >/dev/null
    )
    if ! id -nG "$installer" | tr ' ' '\n' | grep -Fx memreduct >/dev/null; then
        echo 'Bundle install did not add the installing user to memreduct.' >&2
        exit 1
    fi
    systemctl is-enabled --quiet "$unit"
    wait_for_daemon
    runuser -u "$tester" -- /usr/bin/memreduct --lang en ping | grep -F PONG

    gpasswd -d "$installer" memreduct >/dev/null
    systemctl disable --now "$unit"
    (
        cd "$bundle_stage"
        bash install.sh >/dev/null
    )
    if id -nG "$installer" | tr ' ' '\n' | grep -Fx memreduct >/dev/null; then
        echo 'Reinstalling the bundle restored group membership that an administrator removed.' >&2
        exit 1
    fi
    [[ $(systemctl is-enabled "$unit" 2>/dev/null || true) == disabled ]] || {
        echo 'Reinstalling the bundle re-enabled a daemon that the administrator disabled.' >&2
        exit 1
    }
    [[ $(systemctl is-active "$unit" || true) == inactive ]]

    (
        cd "$bundle_stage"
        bash uninstall.sh >/dev/null
    )
    [[ $(systemctl show -p LoadState --value "$unit") == not-found ]]
    [[ ! -e "$socket" ]]
    for binary in memreduct memreduct-daemon memreduct-tray memreduct-gui; do
        [[ ! -e "/usr/local/bin/$binary" && ! -e "/usr/bin/$binary" ]]
    done
    echo "Standalone bundle $version passed install and uninstall checks."
fi

if [[ -n "$legacy_deb" ]]; then
    [[ $(dpkg-deb -f "$legacy_deb" Package) == memreduct ]]
    [[ $(dpkg-deb -f "$legacy_deb" Version) == 1.1.0 ]]
    cp "$legacy_deb" "$stage/published-1.1.0.deb"

    echo 'Checking migration from the published v1.1.0 Debian package…'
    install_package "$stage/published-1.1.0.deb" 1.1.0
    systemctl is-enabled --quiet "$unit"
    systemctl is-active --quiet "$unit"
    MEMREDUCT_RESTORE_LEGACY_SERVICE=0 install_package "$stage/current.deb" "$version"
    [[ $(systemctl is-enabled "$unit" 2>/dev/null || true) == disabled ]]
    [[ $(systemctl is-active "$unit" || true) == inactive ]]
    apt-get -y purge memreduct

    install_package "$stage/published-1.1.0.deb" 1.1.0
    systemctl is-enabled --quiet "$unit"
    systemctl is-active --quiet "$unit"
    MEMREDUCT_RESTORE_LEGACY_SERVICE=1 install_package "$stage/current.deb" "$version"
    systemctl is-enabled --quiet "$unit"
    wait_for_daemon
    [[ $(stat -c '%a:%U:%G' "$socket") == 660:root:memreduct ]]
    apt-get -y purge memreduct
fi
