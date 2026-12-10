#!/usr/bin/env bash
set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

echo "=== Mem Reduct Linux - Build & Installation ==="

package_state=$(dpkg-query -W -f='${db:Status-Status}' memreduct 2>/dev/null || true)
if [ -n "$package_state" ] && [ "$package_state" != not-installed ]; then
    echo 'Purge the memreduct Debian package with apt before using this installer.' >&2
    exit 1
fi

# Standalone bundles keep binaries in bin/; source checkouts use Cargo's output.
BIN_DIR="$ROOT_DIR/bin"
if [ ! -f "$BIN_DIR/memreduct" ]; then
    BIN_DIR="$ROOT_DIR/target/release"
fi

# Build release binaries if needed
if [ ! -f "$BIN_DIR/memreduct" ] || [ ! -f "$BIN_DIR/memreduct-daemon" ] || [ ! -f "$BIN_DIR/memreduct-tray" ] || [ ! -f "$BIN_DIR/memreduct-gui" ]; then
    echo "[1/5] Building release binaries via Cargo..."
    export PATH="$HOME/.cargo/bin:$PATH"
    cd "$ROOT_DIR"
    cargo build --release
    BIN_DIR="$ROOT_DIR/target/release"
else
    echo "[1/5] Using existing release binaries (skip build)..."
fi

# Install binaries to /usr/local/bin
echo "[2/5] Installing binaries to /usr/local/bin..."
sudo install -m 755 "$BIN_DIR/memreduct" /usr/local/bin/memreduct
sudo install -m 755 "$BIN_DIR/memreduct-daemon" /usr/local/bin/memreduct-daemon
sudo install -m 755 "$BIN_DIR/memreduct-tray" /usr/local/bin/memreduct-tray
sudo install -m 755 "$BIN_DIR/memreduct-gui" /usr/local/bin/memreduct-gui
sudo ln -sf /usr/local/bin/memreduct-daemon /usr/bin/memreduct-daemon
sudo ln -sf /usr/local/bin/memreduct /usr/bin/memreduct
sudo ln -sf /usr/local/bin/memreduct-tray /usr/bin/memreduct-tray
sudo ln -sf /usr/local/bin/memreduct-gui /usr/bin/memreduct-gui

# Install systemd service
echo "[3/5] Installing systemd service..."
if ! getent group memreduct >/dev/null; then
    sudo groupadd --system memreduct
fi
if [ ! -f /etc/systemd/system/memreduct.service ]; then
    first_install=1
else
    first_install=0
fi
# Members of memreduct may ask the daemon to clean memory without a password.
# Add the installer's invoking user only on a fresh install; later upgrades
# must not restore membership that an administrator removed.
if [ "$first_install" = 1 ]; then
    INSTALL_USER="${SUDO_USER:-${USER:-}}"
    if [ -n "$INSTALL_USER" ] && [ "$INSTALL_USER" != "root" ] && id "$INSTALL_USER" >/dev/null 2>&1; then
        if ! id -nG "$INSTALL_USER" | tr ' ' '\n' | grep -qx memreduct; then
            sudo usermod -aG memreduct "$INSTALL_USER"
            echo "Added $INSTALL_USER to the memreduct group. Log out and back in to enable tray/GUI cleanup."
        fi
    fi
fi
sudo install -m 644 "$ROOT_DIR/systemd/memreduct.service" /etc/systemd/system/memreduct.service
sudo systemctl daemon-reload
if [ "$first_install" = 1 ]; then
    sudo systemctl enable --now memreduct.service
else
    # Do not re-enable a service that an administrator disabled.
    sudo systemctl try-restart memreduct.service
fi

# Install Polkit policy
echo "[4/5] Installing Polkit policy..."
if [ -d /usr/share/polkit-1/actions ]; then
    sudo install -m 644 "$ROOT_DIR/polkit/org.memreduct.policy" /usr/share/polkit-1/actions/org.memreduct.policy
fi

# Install Desktop Application entry & icon
echo "[5/5] Installing Desktop entry and App icon..."
sudo mkdir -p /usr/share/icons/hicolor/scalable/apps
sudo install -m 644 "$ROOT_DIR/assets/icon.svg" /usr/share/icons/hicolor/scalable/apps/memreduct.svg
sudo install -m 644 "$ROOT_DIR/assets/memreduct.desktop" /usr/share/applications/memreduct.desktop

# Create a system-wide autostart entry for the tray app. Using $HOME here
# would target /root when the script is run with sudo.
AUTOSTART_DIR="/etc/xdg/autostart"
sudo mkdir -p "$AUTOSTART_DIR"
cat << 'EOF' | sudo tee "$AUTOSTART_DIR/memreduct-tray.desktop" >/dev/null
[Desktop Entry]
Type=Application
Name=Mem Reduct Tray
Comment=System Memory Monitor & Cleaner Indicator
Exec=/usr/local/bin/memreduct-tray
Icon=memreduct
Terminal=false
Categories=System;Monitor;
X-GNOME-Autostart-enabled=true
EOF

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    sudo gtk-update-icon-cache -f /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi

echo ""
echo "Installation completed successfully!"
echo ""
echo "Now you can:"
echo " 1. Search 'Mem Reduct' in GNOME Applications and pin it to Dock"
echo " 2. Restart tray indicator: killall memreduct-tray; memreduct-tray &"
echo " 3. Clean memory from hotkey: memreduct clean --all --notify"
