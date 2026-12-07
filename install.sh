#!/bin/sh
# Build bolt-uhid and install it system-wide: the binary, the systemd
# template unit and the udev rule that starts one instance per receiver.
#
# Run as your normal user; only the installation steps use sudo.
#
#   ./install.sh            build, install, (re)start
#   ./install.sh uninstall  stop and remove everything again

set -eu

if [ "$(id -u)" -eq 0 ]; then
    echo "run this as your normal user; it uses sudo where needed" >&2
    exit 1
fi

cd "$(dirname "$0")"

BIN=/usr/local/bin/bolt-uhid
UNIT=/etc/systemd/system/bolt-uhid@.service
RULE=/etc/udev/rules.d/70-bolt-uhid.rules

install_all() {
    cargo build --release --locked

    sudo install -Dm755 target/release/bolt-uhid "$BIN"
    sudo install -Dm644 bolt-uhid@.service "$UNIT"
    sudo install -Dm644 70-bolt-uhid.rules "$RULE"

    sudo systemctl daemon-reload
    sudo udevadm control --reload

    # Running instances pick up the new binary; a synthetic "add" for Bolt
    # receivers starts instances for those that have none yet.
    sudo systemctl try-restart 'bolt-uhid@*.service'
    sudo udevadm trigger --action=add --subsystem-match=hidraw --property-match=ID_MODEL_ID=c548
    sudo udevadm settle

    systemctl list-units 'bolt-uhid@*' --no-legend
}

uninstall_all() {
    sudo systemctl stop 'bolt-uhid@*.service'
    sudo systemctl reset-failed 'bolt-uhid@*.service' 2>/dev/null || true
    sudo rm -f "$BIN" "$UNIT" "$RULE"

    sudo systemctl daemon-reload
    sudo udevadm control --reload
}

case "${1:-install}" in
    install) install_all ;;
    uninstall) uninstall_all ;;
    *)
        echo "usage: $0 [install|uninstall]" >&2
        exit 2
        ;;
esac
