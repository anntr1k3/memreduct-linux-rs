#!/usr/bin/env bash
set -e

echo "=== Mem Reduct Linux - Uninstallation ==="

package_state=$(dpkg-query -W -f='${db:Status-Status}' memreduct 2>/dev/null || true)
if [ -n "$package_state" ] && [ "$package_state" != not-installed ]; then
    echo 'Use apt to remove the memreduct Debian package.' >&2
    exit 1
fi

echo "Stopping services..."
sudo systemctl disable --now memreduct.service 2>/dev/null || true

echo "Removing installed files..."
sudo rm -f /usr/local/bin/memreduct /usr/bin/memreduct
sudo rm -f /usr/local/bin/memreduct-daemon /usr/bin/memreduct-daemon
sudo rm -f /usr/local/bin/memreduct-tray /usr/bin/memreduct-tray
sudo rm -f /usr/local/bin/memreduct-gui /usr/bin/memreduct-gui
sudo rm -f /etc/systemd/system/memreduct.service
sudo rm -f /usr/share/polkit-1/actions/org.memreduct.policy
sudo rm -f /usr/share/applications/memreduct.desktop
sudo rm -f /usr/share/icons/hicolor/scalable/apps/memreduct.svg
sudo rm -f /etc/xdg/autostart/memreduct-tray.desktop
rm -f "$HOME/.config/autostart/memreduct-tray.desktop"

sudo systemctl daemon-reload
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    sudo gtk-update-icon-cache -f /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    sudo update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi

echo "Uninstallation complete."
