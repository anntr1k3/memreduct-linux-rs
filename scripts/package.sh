#!/usr/bin/env bash
set -eo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

VERSION=$(grep -m1 'version = ' "$ROOT_DIR/Cargo.toml" | cut -d '"' -f 2)
ARCH=$(dpkg --print-architecture 2>/dev/null || true)
if [[ -z "$ARCH" ]]; then
    case "$(uname -m)" in
        x86_64) ARCH="amd64" ;;
        aarch64) ARCH="arm64" ;;
        armv7l) ARCH="armhf" ;;
        *)
            echo "Unsupported architecture: $(uname -m)" >&2
            exit 1
            ;;
    esac
fi
case "$ARCH" in
    amd64) TAR_ARCH="x86_64" ;;
    arm64) TAR_ARCH="aarch64" ;;
    armhf) TAR_ARCH="armv7l" ;;
    *) TAR_ARCH="$ARCH" ;;
esac
DIST_DIR="${MEMREDUCT_DIST_DIR:-"$ROOT_DIR/dist"}"

echo "=== Packaging Mem Reduct Linux v${VERSION} (${ARCH}) ==="

# 1. Build release binaries
export PATH="$HOME/.cargo/bin:$PATH"
cd "$ROOT_DIR"
echo "[1/4] Compiling optimized release binaries..."
cargo build --release --locked
TARGET_DIR=$(cargo metadata --locked --no-deps --format-version 1 |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')

# Keep unrelated files or previous builds in dist.
mkdir -p "$DIST_DIR"
STAGE_DIR=$(mktemp -d "$DIST_DIR/.memreduct-packaging.XXXXXX")
trap 'rm -rf -- "$STAGE_DIR"' EXIT

# 2. Package Debian (.deb)
echo "[2/4] Building Debian package (.deb)..."
DEB_BUILD_DIR="$STAGE_DIR/debian/memreduct"
mkdir -p "$DEB_BUILD_DIR/DEBIAN"
mkdir -p "$DEB_BUILD_DIR/usr/bin"
mkdir -p "$DEB_BUILD_DIR/usr/share/applications"
mkdir -p "$DEB_BUILD_DIR/usr/share/icons/hicolor/scalable/apps"
mkdir -p "$DEB_BUILD_DIR/usr/share/polkit-1/actions"
mkdir -p "$DEB_BUILD_DIR/etc/systemd/system"
mkdir -p "$DEB_BUILD_DIR/etc/xdg/autostart"

# Binaries
cp "$TARGET_DIR/release/"{memreduct,memreduct-daemon,memreduct-tray,memreduct-gui} "$DEB_BUILD_DIR/usr/bin/"

# Assets & Integration
cp "$ROOT_DIR/assets/memreduct.desktop" "$DEB_BUILD_DIR/usr/share/applications/"
cp "$ROOT_DIR/assets/icon.svg" "$DEB_BUILD_DIR/usr/share/icons/hicolor/scalable/apps/memreduct.svg"
cp "$ROOT_DIR/polkit/org.memreduct.policy" "$DEB_BUILD_DIR/usr/share/polkit-1/actions/"
cp "$ROOT_DIR/systemd/memreduct.service" "$DEB_BUILD_DIR/etc/systemd/system/"

cat << 'EOF' > "$DEB_BUILD_DIR/etc/xdg/autostart/memreduct-tray.desktop"
[Desktop Entry]
Type=Application
Name=Mem Reduct Tray
Comment=System Memory Monitor & Cleaner Indicator
Exec=memreduct-tray
Icon=memreduct
Terminal=false
Categories=System;Monitor;
X-GNOME-Autostart-enabled=true
EOF

# Ask Debian's symbols database for the versions required by the linked binaries.
cat << 'EOF' > "$STAGE_DIR/debian/control"
Source: memreduct
Section: utils
Priority: optional
Maintainer: anntr1k3 <https://github.com/anntr1k3/memreduct-linux-rs>

Package: memreduct
Architecture: any
Depends: ${shlibs:Depends}
Description: System memory monitor and cleaner
EOF
SHLIBS_DEPS=$(
    cd "$STAGE_DIR"
    dpkg-shlibdeps -O \
        -edebian/memreduct/usr/bin/memreduct \
        -edebian/memreduct/usr/bin/memreduct-daemon \
        -edebian/memreduct/usr/bin/memreduct-tray \
        -edebian/memreduct/usr/bin/memreduct-gui |
        sed -n 's/^shlibs:Depends=//p'
)
if [[ -z "$SHLIBS_DEPS" ]]; then
    echo "Could not determine the Debian package's shared-library dependencies." >&2
    exit 1
fi

# passwd supplies groupadd; mount supplies swapon and swapoff.
# x11-utils is optional: the GUI only forces X11/XWayland when xwininfo and
# xprop are already present, so minimal and Wayland-only systems stay usable.
cat << EOF > "$DEB_BUILD_DIR/DEBIAN/control"
Package: memreduct
Version: ${VERSION}
Architecture: ${ARCH}
Maintainer: anntr1k3 <https://github.com/anntr1k3/memreduct-linux-rs>
Section: utils
Priority: optional
Homepage: https://github.com/anntr1k3/memreduct-linux-rs
Depends: ${SHLIBS_DEPS}, passwd, mount, init-system-helpers
Suggests: x11-utils
Description: Lightweight system memory monitor and cleaner for Linux
 Pure Rust port of Mem Reduct for Linux.
 Features real-time memory usage badge in system tray, background
 cache dropping, memory compaction, safe swap flush, and dual
 Russian & English language support.
EOF

# DEBIAN/postinst
cat << 'EOF' > "$DEB_BUILD_DIR/DEBIAN/postinst"
#!/bin/sh
set -e

[ "$1" = configure ] || exit 0

if ! getent group memreduct >/dev/null; then
    groupadd --system memreduct
fi
# Add the installing administrator once so the desktop front-ends can reach
# the daemon. Later upgrades must not restore memberships an admin removed.
if [ -z "${2:-}" ]; then
    install_user="${SUDO_USER:-}"
    if [ -z "$install_user" ] && command -v logname >/dev/null 2>&1; then
        install_user=$(logname 2>/dev/null || true)
    fi
    if [ -n "$install_user" ] && [ "$install_user" != root ] && id "$install_user" >/dev/null 2>&1; then
        if ! id -nG "$install_user" | tr ' ' '\n' | grep -qx memreduct; then
            usermod -aG memreduct "$install_user" || true
        fi
    fi
fi
if command -v systemctl >/dev/null 2>&1; then
    start_service=false
    if [ -z "${2:-}" ] ||
        { [ "${MEMREDUCT_RESTORE_LEGACY_SERVICE:-}" = 1 ] &&
          dpkg --compare-versions "$2" lt '1.2.0~'; }; then
        # Older prerm scripts stop and disable the service before this script
        # runs. Only restore it when the administrator explicitly opts in.
        start_service=true
        systemctl --no-reload enable memreduct.service
    fi
    if [ -d /run/systemd/system ]; then
        systemctl daemon-reload
        if "$start_service"; then
            deb-systemd-invoke start memreduct.service
        elif systemctl is-active --quiet memreduct.service; then
            deb-systemd-invoke restart memreduct.service
        fi
    fi
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
EOF
chmod 755 "$DEB_BUILD_DIR/DEBIAN/postinst"

# DEBIAN/prerm
cat << 'EOF' > "$DEB_BUILD_DIR/DEBIAN/prerm"
#!/bin/sh
set -e

if command -v systemctl >/dev/null 2>&1; then
    case "$1" in
        remove|deconfigure)
            if [ -d /run/systemd/system ]; then
                deb-systemd-invoke stop memreduct.service
            fi
            ;;
    esac
    if [ "$1" = remove ]; then
        systemctl --no-reload disable memreduct.service
    fi
fi
EOF
chmod 755 "$DEB_BUILD_DIR/DEBIAN/prerm"

# Refresh the unit cache after dpkg removes the service file.
cat << 'EOF' > "$DEB_BUILD_DIR/DEBIAN/postrm"
#!/bin/sh
set -e

case "$1" in
    remove|purge)
        if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
            systemctl daemon-reload
        fi
        ;;
esac
EOF
chmod 755 "$DEB_BUILD_DIR/DEBIAN/postrm"

dpkg-deb --build --root-owner-group "$DEB_BUILD_DIR" "$DIST_DIR/memreduct_${VERSION}_${ARCH}.deb"

# 3. Package standalone tar.gz bundle
echo "[3/4] Building standalone tar.gz bundle..."
TAR_DIR="$STAGE_DIR/memreduct-v${VERSION}-linux-${TAR_ARCH}"
mkdir -p "$TAR_DIR/bin"
mkdir -p "$TAR_DIR/systemd"
mkdir -p "$TAR_DIR/polkit"
mkdir -p "$TAR_DIR/assets"

cp "$TARGET_DIR/release/"{memreduct,memreduct-daemon,memreduct-tray,memreduct-gui} "$TAR_DIR/bin/"
cp "$ROOT_DIR/systemd/memreduct.service" "$TAR_DIR/systemd/"
cp "$ROOT_DIR/polkit/org.memreduct.policy" "$TAR_DIR/polkit/"
cp "$ROOT_DIR/assets/icon.svg" "$TAR_DIR/assets/"
cp "$ROOT_DIR/assets/memreduct.desktop" "$TAR_DIR/assets/"
cp "$ROOT_DIR/README.md" "$TAR_DIR/"
cp "$ROOT_DIR/README.ru.md" "$TAR_DIR/" 2>/dev/null || true
cp "$ROOT_DIR/LICENSE" "$TAR_DIR/"

cat << 'EOF' > "$TAR_DIR/install.sh"
#!/usr/bin/env bash
set -e

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

echo "=== Installing Mem Reduct Linux ==="

package_state=$(dpkg-query -W -f='${db:Status-Status}' memreduct 2>/dev/null || true)
if [ -n "$package_state" ] && [ "$package_state" != not-installed ]; then
    echo 'Purge the memreduct Debian package with apt before using this installer.' >&2
    exit 1
fi

# Check root/sudo
SUDO=""
if [ "$EUID" -ne 0 ]; then
    if command -v sudo >/dev/null 2>&1; then
        SUDO="sudo"
    else
        echo "Error: root privileges or sudo required." >&2
        exit 1
    fi
fi

echo "[1/4] Installing binaries..."
$SUDO install -m 755 "$DIR/bin/memreduct" /usr/bin/memreduct
$SUDO install -m 755 "$DIR/bin/memreduct-daemon" /usr/bin/memreduct-daemon
$SUDO install -m 755 "$DIR/bin/memreduct-tray" /usr/bin/memreduct-tray
$SUDO install -m 755 "$DIR/bin/memreduct-gui" /usr/bin/memreduct-gui

echo "[2/4] Installing systemd service..."
if ! getent group memreduct >/dev/null; then
    $SUDO groupadd --system memreduct
fi
if [ ! -f /etc/systemd/system/memreduct.service ]; then
    first_install=1
else
    first_install=0
fi
# Add the installer's invoking user only on a fresh install; later upgrades
# must not restore membership that an administrator removed.
if [ "$first_install" = 1 ]; then
    INSTALL_USER="${SUDO_USER:-${USER:-}}"
    if [ -n "$INSTALL_USER" ] && [ "$INSTALL_USER" != "root" ] && id "$INSTALL_USER" >/dev/null 2>&1; then
        if ! id -nG "$INSTALL_USER" | tr ' ' '\n' | grep -qx memreduct; then
            $SUDO usermod -aG memreduct "$INSTALL_USER"
            echo "Added $INSTALL_USER to the memreduct group. Log out and back in to enable tray/GUI cleanup."
        fi
    fi
fi
$SUDO install -m 644 "$DIR/systemd/memreduct.service" /etc/systemd/system/memreduct.service
$SUDO systemctl daemon-reload
if [ "$first_install" = 1 ]; then
    $SUDO systemctl enable --now memreduct.service
else
    # Do not re-enable a service that an administrator disabled.
    $SUDO systemctl try-restart memreduct.service
fi

echo "[3/4] Installing Polkit policy..."
if [ -d /usr/share/polkit-1/actions ]; then
    $SUDO install -m 644 "$DIR/polkit/org.memreduct.policy" /usr/share/polkit-1/actions/org.memreduct.policy
fi

echo "[4/4] Installing Desktop launcher and icons..."
$SUDO mkdir -p /usr/share/icons/hicolor/scalable/apps
$SUDO install -m 644 "$DIR/assets/icon.svg" /usr/share/icons/hicolor/scalable/apps/memreduct.svg
$SUDO install -m 644 "$DIR/assets/memreduct.desktop" /usr/share/applications/memreduct.desktop

AUTOSTART_DIR="/etc/xdg/autostart"
if [ -d "$AUTOSTART_DIR" ]; then
    cat << 'AUTOSTARTEOF' | $SUDO tee "$AUTOSTART_DIR/memreduct-tray.desktop" >/dev/null
[Desktop Entry]
Type=Application
Name=Mem Reduct Tray
Comment=System Memory Monitor & Cleaner Indicator
Exec=memreduct-tray
Icon=memreduct
Terminal=false
Categories=System;Monitor;
X-GNOME-Autostart-enabled=true
AUTOSTARTEOF
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    $SUDO gtk-update-icon-cache -f /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi

echo ""
echo "Installation complete!"
echo "Run 'memreduct-tray &' or launch Mem Reduct from your Applications menu."
EOF
chmod +x "$TAR_DIR/install.sh"

cat << 'EOF' > "$TAR_DIR/uninstall.sh"
#!/usr/bin/env bash
set -e

SUDO=""
if [ "$EUID" -ne 0 ]; then
    if command -v sudo >/dev/null 2>&1; then
        SUDO="sudo"
    else
        echo "Error: root privileges or sudo required." >&2
        exit 1
    fi
fi

echo "=== Uninstalling Mem Reduct Linux ==="
package_state=$(dpkg-query -W -f='${db:Status-Status}' memreduct 2>/dev/null || true)
if [ -n "$package_state" ] && [ "$package_state" != not-installed ]; then
    echo 'Use apt to remove the memreduct Debian package.' >&2
    exit 1
fi

$SUDO systemctl stop memreduct.service 2>/dev/null || true
$SUDO systemctl disable memreduct.service 2>/dev/null || true
$SUDO rm -f /etc/systemd/system/memreduct.service
$SUDO systemctl daemon-reload

$SUDO rm -f /usr/local/bin/memreduct /usr/local/bin/memreduct-daemon /usr/local/bin/memreduct-tray /usr/local/bin/memreduct-gui
$SUDO rm -f /usr/bin/memreduct /usr/bin/memreduct-daemon /usr/bin/memreduct-tray /usr/bin/memreduct-gui
$SUDO rm -f /usr/share/applications/memreduct.desktop
$SUDO rm -f /usr/share/icons/hicolor/scalable/apps/memreduct.svg
$SUDO rm -f /usr/share/polkit-1/actions/org.memreduct.policy
$SUDO rm -f /etc/xdg/autostart/memreduct-tray.desktop

killall memreduct-tray 2>/dev/null || true
killall memreduct-gui 2>/dev/null || true
echo "Uninstallation complete."
EOF
chmod +x "$TAR_DIR/uninstall.sh"

tar -czf "$DIST_DIR/memreduct-v${VERSION}-linux-${TAR_ARCH}.tar.gz" -C "$STAGE_DIR" "${TAR_DIR##*/}"

# 4. Checksums
echo "[4/4] Calculating SHA256 checksums..."
(cd "$DIST_DIR" && sha256sum "memreduct_${VERSION}_${ARCH}.deb" "memreduct-v${VERSION}-linux-${TAR_ARCH}.tar.gz" > SHA256SUMS.txt)

echo ""
echo "=== Packaging successfully completed! ==="
ls -lh "$DIST_DIR"
cat "$DIST_DIR/SHA256SUMS.txt"
